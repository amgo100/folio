// The local formatting panel as a web component in Chromium, on the
// stand-in cores (`toy.mjs`, `style-toy.mjs`, `formatting-toy.mjs`): bold
// pressed and written as a tracked override, a size typed in its field, an
// alignment chosen, an override removed from the list, and the panel
// hidden in strict mode. Served as `style-element.test.mjs` serves the
// style editor. Needs Playwright and its Chromium; without them the test
// is skipped.

import { test } from "node:test";
import assert from "node:assert/strict";
import { join } from "node:path";

import { chromium, serve, sourceImports } from "../../test/browser.mjs";

const here = import.meta.dirname;
const roots = {
  panels: join(here, ".."),
  editor: join(here, "../../editor"),
  viewer: join(here, "../../viewer/dist"),
  client: join(here, "../../client/dist"),
  nm: join(here, "../../../node_modules"),
};

const MAIN = "#question(marks: 3)[\n#part[Find the force.]\n]\n";
const SHEET = "question {\n  space-before: 6pt;\n}\n";

const page = (formatting) => `<!doctype html>
<script type="importmap">${JSON.stringify({ imports: sourceImports })}</script>
<folio-local-formatting id="local"></folio-local-formatting>
<script type="module">
  import { EditorSession } from "@folio/editor";
  import { LocalFormatting, Panels, StyleEditor } from "/panels/src/index.ts";
  import { defineLocalFormatting } from "/panels/src/formatting-element.ts";
  import { toyPanels } from "/panels/test/toy.mjs";
  import { styleCore } from "/panels/test/style-toy.mjs";
  import { readOverrides, writeOverrides } from "/panels/test/formatting-toy.mjs";
  defineLocalFormatting();
  const formatting = ${JSON.stringify(formatting)};
  const { editing, panels: core } = toyPanels({ "main.fol": ${JSON.stringify(MAIN)}, "main.fsty": ${JSON.stringify(SHEET)} });
  readOverrides(core, editing);
  const session = new EditorSession(editing);
  window.errors = [];
  session.onError = (e) => window.errors.push(String(e));
  const panels = new Panels(session, core, { variant: "paper" }, { checkDelay: 0, caretDelay: 0 });
  panels.subscribe((e) => { if (e.kind === "error") window.errors.push(String(e.error)); });
  const styles = styleCore(editing, formatting);
  writeOverrides(styles, editing, formatting);
  const editor = new StyleEditor(panels, styles);
  const local = new LocalFormatting(panels, editor);
  const $ = (id) => document.getElementById(id);
  $("local").model = local;
  window.settled = async () => {
    await session.settled();
    await panels.settled();
    await editor.refresh();
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    const shadow = $("local").shadowRoot;
    return {
      main: editing.files.get("main.fol"),
      hidden: $("local").hidden,
      bold: shadow.querySelector("[data-key=bold]")?.getAttribute("aria-pressed") ?? null,
      overrides: [...shadow.querySelectorAll(".override span")].map((s) => s.textContent),
      errors: window.errors,
      error: local.error,
    };
  };
  window.ready = (async () => {
    await session.open("main.fol");
    await session.select("main.fol", 5, 5);
    await panels.refreshAll();
    return true;
  })();
</script>`;

async function open(browser, formatting) {
  const server = await serve(page(formatting), roots);
  const tab = await browser.newPage();
  await tab.goto(`http://127.0.0.1:${server.address().port}/`);
  await tab.evaluate(() => window.ready);
  return { tab, server };
}

test("the local formatting panel writes tracked overrides and lists them", { skip: !chromium }, async () => {
  const browser = await chromium.launch();
  let server = null;
  try {
    const opened = await open(browser, { kind: "overrides" });
    server = opened.server;
    const tab = opened.tab;
    let state = await tab.evaluate(() => window.settled());
    assert.deepEqual(state.errors, []);
    assert.equal(state.hidden, false);
    assert.equal(state.bold, "false");
    assert.deepEqual(state.overrides, []);

    const local = tab.locator("#local");
    await local.getByRole("button", { name: "Bold" }).click();
    state = await tab.evaluate(() => window.settled());
    assert.match(state.main, /override: \(font-weight: 700\)/u);
    assert.equal(state.bold, "true");
    assert.deepEqual(state.overrides, ["font-weight"]);

    await local.getByRole("textbox", { name: "Font size" }).fill("14pt");
    await local.getByRole("textbox", { name: "Font size" }).press("Enter");
    state = await tab.evaluate(() => window.settled());
    assert.match(state.main, /font-size: 14pt/u);

    await local.getByRole("button", { name: "Align: centre" }).click();
    state = await tab.evaluate(() => window.settled());
    assert.match(state.main, /align: center/u);

    await local.getByRole("button", { name: "Remove font-weight" }).click();
    state = await tab.evaluate(() => window.settled());
    assert.doesNotMatch(state.main, /font-weight/u);
    assert.deepEqual(state.overrides.sort(), ["align", "font-size"]);
    assert.deepEqual(state.errors, []);
    assert.equal(state.error, null);
  } finally {
    await browser.close();
    server?.close();
  }
});

test("the local formatting panel is hidden in strict mode", { skip: !chromium }, async () => {
  const browser = await chromium.launch();
  let server = null;
  try {
    const opened = await open(browser, { kind: "id-rule", sheet: "overrides.fsty" });
    server = opened.server;
    const state = await opened.tab.evaluate(() => window.settled());
    assert.equal(state.hidden, true);
    assert.deepEqual(state.errors, []);
  } finally {
    await browser.close();
    server?.close();
  }
});
