// The step editor as a web component in Chromium, on the stand-in cores
// (`toy.mjs`, `step-toy.mjs`): a badge dragged to another step and moved
// back by keys, an effect written in the chosen control's field, a step
// previewed, and a live region's samples edited in its table, each made
// through the session. Served as `element.test.mjs` serves the other
// panels. Needs Playwright and its Chromium; without them the test is
// skipped.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { existsSync, readFileSync } from "node:fs";
import { createRequire, stripTypeScriptTypes } from "node:module";
import { join, normalize } from "node:path";

const require = createRequire(import.meta.url);
let chromium = null;
try {
  const playwright = require("playwright");
  if (existsSync(playwright.chromium.executablePath())) chromium = playwright.chromium;
} catch {
  // No Playwright: skipped.
}

const here = import.meta.dirname;
const roots = {
  panels: join(here, ".."),
  editor: join(here, "../../editor"),
  viewer: join(here, "../../viewer/dist"),
  client: join(here, "../../client/dist"),
  nm: join(here, "../../../node_modules"),
};

const cm = (name, file = "dist/index.js") => [name, `/nm/${name}/${file}`];
const imports = Object.fromEntries([
  ["@folio/editor", "/editor/src/index.ts"],
  ["@folio/client", "/client/index.js"],
  ["@folio/viewer", "/viewer/index.js"],
  ["@folio/viewer/element", "/viewer/element.js"],
  ...["state", "view", "language", "autocomplete", "lint", "streamparser"].map((p) => cm(`@codemirror/${p}`)),
  ...["common", "highlight", "lr"].map((p) => cm(`@lezer/${p}`)),
  cm("style-mod", "src/style-mod.js"),
  cm("w3c-keyname", "index.js"),
  cm("crelt", "index.js"),
  cm("@marijn/find-cluster-break", "src/index.js"),
]);

const MAIN = '#slide[\n= Motion\n#uncover(on: "2-")[Later.]\n#live[angle]\n]\n';

const page = `<!doctype html>
<script type="importmap">${JSON.stringify({ imports })}</script>
<folio-step-editor id="steps"></folio-step-editor>
<script type="module">
  import { EditorSession } from "@folio/editor";
  import { Panels, StepEditor } from "/panels/src/index.ts";
  import { defineStepEditor } from "/panels/src/step-element.ts";
  import { toyPanels } from "/panels/test/toy.mjs";
  import { stepCore } from "/panels/test/step-toy.mjs";
  defineStepEditor();
  const { editing, panels: core } = toyPanels({ "main.fol": ${JSON.stringify(MAIN)} });
  const session = new EditorSession(editing);
  window.errors = [];
  session.onError = (e) => window.errors.push(String(e));
  const panels = new Panels(session, core, { variant: null, target: "pdf" }, { checkDelay: 0, caretDelay: 0 });
  window.shown = [];
  panels.subscribe((e) => {
    if (e.kind === "error") window.errors.push(String(e.error));
    if (e.kind === "page") window.shown.push(e.index);
  });
  const editor = new StepEditor(panels, stepCore(editing));
  const $ = (id) => document.getElementById(id);
  $("steps").model = editor;
  window.select = (offset) => session.select("main.fol", offset, offset);
  window.settled = async () => {
    await session.settled();
    await panels.settled();
    // The edits a drop, a key or a field asked for, made before reading.
    await editor.settled();
    await panels.steps.refresh();
    await editor.refresh();
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    const shadow = $("steps").shadowRoot;
    return {
      main: editing.files.get("main.fol"),
      text: shadow.textContent,
      columns: [...shadow.querySelectorAll("[part=step]")].map((c) => [...c.querySelectorAll("[part=badge]")].map((b) => b.textContent)),
      samples: [...shadow.querySelectorAll("[part=samples] tr")].slice(1).map((r) => [...r.querySelectorAll("input")].map((i) => i.value)),
      errors: window.errors,
      editorError: editor.error,
      shown: window.shown,
    };
  };
  window.ready = (async () => {
    await session.open("main.fol");
    await session.select("main.fol", 3, 3);
    await panels.refreshAll();
    return true;
  })();
</script>`;

function serveFiles() {
  return createServer((req, res) => {
    const url = new URL(req.url, "http://localhost");
    if (url.pathname === "/") {
      res.writeHead(200, { "content-type": "text/html" });
      res.end(page);
      return;
    }
    const [, root, ...rest] = url.pathname.split("/");
    const base = roots[root];
    const path = base && normalize(join(base, ...rest));
    if (!path || !path.startsWith(base) || !existsSync(path)) {
      res.writeHead(404);
      res.end();
      return;
    }
    let text = readFileSync(path, "utf8");
    if (path.endsWith(".ts")) text = stripTypeScriptTypes(text);
    res.writeHead(200, { "content-type": "text/javascript" });
    res.end(text);
  });
}

test("the step editor moves badges, writes effects and edits samples", { skip: !chromium }, async () => {
  const server = serveFiles();
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const browser = await chromium.launch();
  try {
    const tab = await browser.newPage();
    await tab.goto(`http://127.0.0.1:${server.address().port}/`);
    await tab.evaluate(() => window.ready);
    let state = await tab.evaluate(() => window.settled());
    assert.deepEqual(state.errors, []);
    assert.deepEqual(state.columns, [[], ["#uncover 2-"]]);

    // A step previewed from its column's heading.
    const steps = tab.locator("#steps");
    await steps.getByRole("button", { name: "Step 2" }).click();
    state = await tab.evaluate(() => window.settled());
    // The toy lays each slide out once, as a PDF build's editor does: step 2 is on its page.
    assert.deepEqual(state.shown, [0]);

    // A badge dragged to step 1.
    await steps.locator("[part=badge]").dragTo(steps.locator("[part=step]").first());
    state = await tab.evaluate(() => window.settled());
    assert.match(state.main, /#uncover\(on: "1-"\)/u);
    assert.deepEqual(state.columns, [["#uncover 1-"], []]);

    // Chosen, then moved back a step by keys.
    await steps.locator("[part=badge]").click();
    // The choice drawn first: the redraw it asks for must not race the key.
    await tab.evaluate(() => window.settled());
    await steps.locator("[part=badge][aria-pressed=true]").waitFor();
    await steps.locator("[part=badge]").press("Alt+ArrowRight");
    state = await tab.evaluate(() => window.settled());
    assert.match(state.main, /#uncover\(on: "2-"\)/u, `the key did not move the badge: ${state.editorError ?? "no error"}`);

    // An effect written in the chosen control's field.
    const entrance = steps.locator("[part=control] input[aria-label=entrance]");
    await entrance.fill("fade");
    await entrance.press("Enter");
    state = await tab.evaluate(() => window.settled());
    assert.match(state.main, /#uncover\(on: "2-", entrance: "fade"\)/u);

    // The live region's samples: a sample added in the blank row, then edited.
    const at = state.main.indexOf("#live") + 2;
    await tab.evaluate((offset) => window.select(offset), at);
    state = await tab.evaluate(() => window.settled());
    assert.deepEqual(state.samples, [["", ""]]);
    const fresh = steps.locator("[part=samples] input[aria-label='angle in a new sample']");
    await fresh.fill("30");
    await fresh.press("Enter");
    state = await tab.evaluate(() => window.settled());
    assert.match(state.main, /#live\(samples: "angle=30"\)/u);
    assert.deepEqual(state.samples, [["30", ""], ["", ""]]);
    const speed = steps.locator("[part=samples] input[aria-label='speed in sample 1']");
    await speed.fill("12");
    await speed.press("Enter");
    state = await tab.evaluate(() => window.settled());
    assert.match(state.main, /#live\(samples: "angle=30 speed=12"\)/u);
    await steps.getByRole("button", { name: "Remove sample 1" }).click();
    state = await tab.evaluate(() => window.settled());
    assert.match(state.main, /#live\(samples: ""\)/u);
    assert.deepEqual(state.errors, []);
    assert.equal(state.editorError, null);
  } finally {
    await browser.close();
    server.close();
  }
});
