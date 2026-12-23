// Keystroke to pixels (SPEC §12.4, §14.1, #147): `<folio-editor>` in
// Chromium, on the real addon, typing into the acceptance exam, each
// keystroke timed from its key event to the paint of the page's canvas
// with it, by the paint's own timestamp (the start of the next frame, when
// the frame holding the paint has been presented, is reported too), against the M8 exit criterion of two frames at 60 Hz.
// The core is `addonCore` with `folio-node`'s typing fast path, run in
// Node behind a Playwright binding, as Folio Studio runs it in a utility
// process behind a MessagePort; its display lists cross as base64.
//
//     node test/typing.mjs <path to folio.node> <exam directory> [variant] [--slow | --functional]
//
// The variant is `exam` when left out. `--slow` leaves the fast path out,
// for comparison; `--functional` checks that every keystroke took the
// fast path and was drawn without timing it, for an unoptimised addon
// (`cargo test -p folio-node`). Keystrokes come 120 ms apart, as a quick
// typist's do. Needs Playwright and its Chromium, and @folio/viewer and
// @folio/client built (`npm run check`); without them it is skipped.

import { createRequire, stripTypeScriptTypes } from "node:module";
import { createServer } from "node:http";
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join, normalize, relative, sep } from "node:path";
import assert from "node:assert/strict";

import { addonCore } from "../src/index.ts";

const args = process.argv.slice(2);
const slow = args.includes("--slow");
const functional = args.includes("--functional");
const [addonPath, root, variant = "exam"] = args.filter((a) => !a.startsWith("--"));
const require = createRequire(import.meta.url);
const { Project, Editor, Typing } = require(addonPath);
let chromium = null;
try {
  const playwright = require("playwright");
  if (existsSync(playwright.chromium.executablePath())) chromium = playwright.chromium;
} catch {
  // No Playwright: skipped.
}
const here = import.meta.dirname;
if (!chromium || !existsSync(join(here, "../../viewer/dist/index.js")) || !existsSync(join(here, "../../client/dist/index.js"))) {
  console.log("skipped: needs Playwright's Chromium and @folio/viewer and @folio/client built");
  process.exit(0);
}

// Two frames at 60 Hz.
const FRAMES = 2;
const FRAME = 1000 / 60;
const PATH = "main.fol";
// Where the caret goes: inside a sentence of the instructions, of a
// question's stem and of two of its parts.
const PLACES = ["shown in brackets", "rides along a straight", "Show that she travels", "written in terms"];
const TYPED = "quickly ";

function files(dir) {
  return readdirSync(dir)
    .sort()
    .flatMap((name) => {
      const path = join(dir, name);
      return statSync(path).isDirectory() ? files(path) : [path];
    });
}
const all = files(root).map((path) => [relative(root, path).split(sep).join("/"), path]);
const text = (name) => {
  const found = all.find(([p]) => p === name);
  return found ? readFileSync(found[1], "utf8") : null;
};
const project = new Project(text("folio.toml"), text("folio.lock"));
for (const [path, disk] of all) {
  if (path === "folio.toml" || path === "folio.lock") continue;
  if (path.endsWith(".fol") || path.endsWith(".fsty")) project.setSource(path, readFileSync(disk, "utf8"));
  else project.setFile(path, readFileSync(disk));
}
const typing = slow ? null : new Typing("pdf", variant);
// Why each keystroke that took the full path took it.
const slowReasons = [];
if (typing) {
  const typeText = typing.typeText.bind(typing);
  typing.typeText = (...args) => {
    const keystroke = typeText(...args);
    if (keystroke.slow) slowReasons.push(`${keystroke.slow} ${JSON.stringify(args.slice(1))}`);
    return keystroke;
  };
}
const core = addonCore(project, new Editor(), { target: "pdf", variant }, typing);

// Values cross the binding as JSON: bytes as base64.
function pack(value) {
  if (value instanceof Uint8Array) return { b64: Buffer.from(value).toString("base64") };
  if (Array.isArray(value)) return value.map(pack);
  if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, pack(v)]));
  return value;
}

const roots = {
  editor: join(here, "../src"),
  viewer: join(here, "../../viewer/dist"),
  client: join(here, "../../client/dist"),
};
const bare = [
  ['"@folio/viewer/element"', '"/viewer/element.js"'],
  ['"@folio/viewer"', '"/viewer/index.js"'],
  ['"@folio/client"', '"/client/index.js"'],
];
const page = `<!doctype html>
<style>body { margin: 0 } folio-editor { width: 900px }</style>
<folio-editor id="e"></folio-editor>
<script type="module">
  import { defineFolioEditor } from "/editor/element.ts";
  defineFolioEditor();
  const unpack = (v) => {
    if (Array.isArray(v)) return v.map(unpack);
    if (v && typeof v === "object") {
      if (typeof v.b64 === "string" && Object.keys(v).length === 1) return Uint8Array.from(atob(v.b64), (c) => c.charCodeAt(0));
      return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, unpack(x)]));
    }
    return v;
  };
  const call = async (method, ...args) => {
    // One string each way: Playwright's own serialisation of thousands of
    // small objects, such as a caret map's stops, takes longer than a frame.
    const answer = JSON.parse(await window.folioCore(method, JSON.stringify(args)));
    if (answer.error) throw new Error(answer.error);
    return unpack(answer.value);
  };
  const core = {
    open: (path) => call("open", path),
    transact: (path, label, ops, group) => call("transact", path, label, ops, group),
    undo: (path) => call("undo", path),
    redo: (path) => call("redo", path),
    layout: (options) => call("layout", options),
    carets: (request) => call("carets", request),
    glyphs: (font, size, glyphs) => call("glyphs", font, size, glyphs),
    typedCaret: () => call("typedCaret"),
  };
  const el = document.getElementById("e");
  // Each key event's time, and the time the canvas of the page it changed
  // was painted with it: the first paint of that page (of any page, for
  // an edit without the fast path's page) after the session's change that
  // shows the current list, by the paint's own timestamp.
  window.samples = [];
  // The paint that shows the edit: the next list of the fast path's page,
  // or without it any page's, which the full layout brings.
  // A sample still waiting for its paint: a newer edit ends its wait, and
  // it counts as not drawn.
  let waiting = null;
  const paintOf = (sample, at) => {
    if (waiting) waiting();
    const pages = [...el.shadowRoot.querySelectorAll("folio-page")];
    // A page not made yet is watched as an edit without one.
    const index = at !== null && at < pages.length ? at : null;
    const watched = index === null ? pages : pages.slice(index, index + 1);
    // Any list after the edit holds it: the fast path's page or a layout's.
    const before = pages.map((page) => page.list);
    const shows = (page) => page.list !== before[pages.indexOf(page)];
    const stop = (painted) => {
      for (const page of watched) page.removeEventListener("folio-painted", done);
      waiting = null;
      sample.painted = painted;
      if (painted === null) {
        sample.drawn = null;
        window.samples.push(sample);
        return;
      }
      // The pixels are on screen once the frame the paint was made in is
      // presented: at the start of the next frame.
      requestAnimationFrame(() => {
        sample.drawn = performance.now();
        window.samples.push(sample);
      });
    };
    const done = (e) => {
      if (e.detail.current && shows(e.currentTarget)) stop(e.detail.time);
    };
    for (const page of watched) page.addEventListener("folio-painted", done);
    waiting = () => stop(null);
  };
  let pending = null;
  let session = null;
  el.addEventListener("keydown", (e) => {
    // Where the caret stood when the next key came: it follows the new
    // text a moment after the page, once its stops are in.
    const last = window.samples.at(-1);
    if (last && session && last.caret === undefined) last.caret = session.view().caret;
    pending = { key: e.timeStamp, fast: false };
  }, { capture: true });
  window.ready = el.edit(core, "${PATH}").then((opened) => {
    session = opened;
    session.subscribe((change) => {
      if (!pending) return;
      if (change.kind === "text") {
        pending.fast = Boolean(change.event && change.event.page);
        const sample = pending;
        pending = null;
        paintOf(sample, change.event && change.event.page ? change.event.page.index : null);
      }
    });
    window.place = (offset) => {
      session.focus = { path: "${PATH}", offset };
      session.anchor = { path: "${PATH}", offset };
      el.focus();
    };
    window.settle = async () => {
      await session.settled();
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
      return session.text("${PATH}");
    };
    return el.usesEditContext;
  });
</script>`;

const server = createServer((req, res) => {
  const url = new URL(req.url, "http://localhost");
  if (url.pathname === "/") {
    res.writeHead(200, { "content-type": "text/html" });
    res.end(page);
    return;
  }
  const [, rootName, ...rest] = url.pathname.split("/");
  const base = roots[rootName];
  const path = base && normalize(join(base, ...rest));
  if (!path || (path !== base && !path.startsWith(base + sep)) || !existsSync(path)) {
    res.writeHead(404);
    res.end();
    return;
  }
  let body = readFileSync(path, "utf8");
  if (path.endsWith(".ts")) body = stripTypeScriptTypes(body);
  for (const [from, to] of bare) body = body.replaceAll(`from ${from}`, `from ${to}`);
  res.writeHead(200, { "content-type": "text/javascript" });
  res.end(body);
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));

const browser = await chromium.launch();
let failed = false;
try {
  const tab = await browser.newPage();
  const errors = [];
  tab.on("pageerror", (e) => errors.push(e));
  tab.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  await tab.exposeFunction("folioCore", async (method, callArgs) => {
    try {
      return JSON.stringify({ value: pack(await core[method](...JSON.parse(callArgs))) });
    } catch (error) {
      return JSON.stringify({ error: String(error?.message ?? error) });
    }
  });
  await tab.goto(`http://127.0.0.1:${server.address().port}/`);
  assert.equal(await tab.evaluate(() => window.ready), true, "the editor takes input through EditContext");
  await tab.evaluate(() => window.settle());

  for (const place of PLACES) {
    const source = await tab.evaluate(() => window.settle());
    const at = Buffer.byteLength(source.slice(0, source.indexOf(place) + place.length), "utf8");
    assert.ok(source.includes(place), `the exam has "${place}"`);
    await tab.evaluate((offset) => window.place(offset), at);
    // A layout first, so that the fast path starts from the pages shown.
    await tab.evaluate(() => window.settle());
    for (const ch of " " + TYPED.trimEnd()) {
      const drawn = await tab.evaluate(() => window.samples.length);
      await tab.keyboard.type(ch);
      await new Promise((r) => setTimeout(r, 120));
      // An unoptimised addon on a loaded machine may take longer than the
      // gap: each keystroke is drawn before the next, so that none merge.
      if (functional) await tab.waitForFunction((n) => window.samples.length > n, drawn);
    }
    const typed = await tab.evaluate(() => window.settle());
    assert.ok(typed.includes(place + " " + TYPED.trimEnd()), `typed after "${place}"`);
  }
  assert.deepEqual(errors, []);

  const all = await tab.evaluate(() => window.samples);
  const samples = all.filter((s) => s.drawn !== null);
  if (slowReasons.length) console.log(`the full path: ${slowReasons.join(", ")}`);
  // The criterion is timed to the paint (#147); the frame after it, when
  // the frame holding the paint has been presented, is reported beside it.
  const times = samples.map((s) => s.painted - s.key).sort((a, b) => a - b);
  const presented = samples.map((s) => s.drawn - s.key).sort((a, b) => a - b);
  const fast = samples.filter((s) => s.fast).length;
  const at = (xs, p) => xs[Math.min(xs.length - 1, Math.ceil((p / 100) * xs.length) - 1)];
  const pct = (p) => at(times, p);
  const limit = FRAMES * FRAME;
  console.log(
    `${samples.length} keystrokes, ${fast} on the fast path; key event to the page's paint: ` +
    `median ${pct(50).toFixed(1)} ms, p95 ${pct(95).toFixed(1)} ms, max ${times.at(-1).toFixed(1)} ms ` +
    `(two frames: ${limit.toFixed(1)} ms); to the next frame: median ${at(presented, 50).toFixed(1)} ms, ` +
    `p95 ${at(presented, 95).toFixed(1)} ms`,
  );
  if (!slow) {
    assert.equal(samples.length, PLACES.length * TYPED.length, "every keystroke was drawn");
    assert.equal(fast, samples.length, `every keystroke took the fast path (the others: ${slowReasons.join(", ")})`);
    // The caret moves with every keystroke, before the full layout.
    samples.forEach((s, i) => {
      if (i % TYPED.length === TYPED.length - 1) return;
      assert.ok(s.caret, `keystroke ${i} draws a caret`);
      const before = i % TYPED.length === 0 ? null : samples[i - 1].caret;
      if (before) assert.ok(s.caret.x !== before.x || s.caret.y !== before.y, `keystroke ${i} moves the caret`);
    });
    if (!functional) {
      assert.ok(pct(95) <= limit, `the 95th percentile, ${pct(95).toFixed(1)} ms, is within two frames`);
    }
  }
} catch (error) {
  failed = true;
  console.error(error);
} finally {
  await browser.close();
  server.close();
}
process.exit(failed ? 1 : 0);
