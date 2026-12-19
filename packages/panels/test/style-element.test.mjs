// The style editor and the master editor as web components in Chromium,
// on the stand-in cores (`toy.mjs`, `style-toy.mjs`): a declaration edited
// in its field, a property added to a rule, a tracked override in local
// mode and a new page master, each made through the session. Served as
// `element.test.mjs` serves the other panels. Needs Playwright and its
// Chromium; without them the test is skipped.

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

const MAIN = "#question(marks: 3)[\n#part[Find the force.]\n]\n";
const SHEET = "question {\n  space-before: 6pt;\n}\n";

const page = `<!doctype html>
<script type="importmap">${JSON.stringify({ imports })}</script>
<folio-style-editor id="styles"></folio-style-editor>
<folio-master-editor id="masters"></folio-master-editor>
<script type="module">
  import { EditorSession } from "@folio/editor";
  import { MasterEditor, Panels, StyleEditor } from "/panels/src/index.ts";
  import { defineStyleEditors } from "/panels/src/style-element.ts";
  import { toyPanels } from "/panels/test/toy.mjs";
  import { styleCore } from "/panels/test/style-toy.mjs";
  defineStyleEditors();
  const { editing, panels: core } = toyPanels({ "main.fol": ${JSON.stringify(MAIN)}, "main.fsty": ${JSON.stringify(SHEET)} });
  const session = new EditorSession(editing);
  window.errors = [];
  session.onError = (e) => window.errors.push(String(e));
  const panels = new Panels(session, core, { variant: "paper" }, { checkDelay: 0, caretDelay: 0 });
  panels.subscribe((e) => { if (e.kind === "error") window.errors.push(String(e.error)); });
  const styles = styleCore(editing);
  // Each declaration edit asked of the core, to see an edit made once.
  window.declarationCalls = 0;
  const setDeclaration = styles.setDeclaration.bind(styles);
  styles.setDeclaration = (...args) => { window.declarationCalls += 1; return setDeclaration(...args); };
  const editor = new StyleEditor(panels, styles);
  const masters = new MasterEditor(panels, styles, { delay: 0 });
  const $ = (id) => document.getElementById(id);
  $("styles").model = editor;
  $("masters").model = masters;
  window.settled = async () => {
    await session.settled();
    await panels.settled();
    await editor.refresh();
    await masters.refresh();
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    const shadow = (id) => $(id).shadowRoot;
    return {
      sheet: editing.files.get("main.fsty"),
      main: editing.files.get("main.fol"),
      declarations: [...shadow("styles").querySelectorAll("[part=declaration]")].map((p) => p.textContent),
      formatting: shadow("styles").querySelector("[part=formatting]")?.textContent ?? null,
      masters: [...shadow("masters").querySelectorAll("[part=rule] code")].map((c) => c.textContent),
      errors: window.errors,
      editorError: editor.error,
      declarationCalls: window.declarationCalls,
    };
  };
  window.ready = (async () => {
    await session.open("main.fol");
    await session.select("main.fol", 5, 5);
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

test("the style editor and the master editor draw and make their edits", { skip: !chromium }, async () => {
  const server = serveFiles();
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const browser = await chromium.launch();
  try {
    const tab = await browser.newPage();
    await tab.goto(`http://127.0.0.1:${server.address().port}/`);
    await tab.evaluate(() => window.ready);
    let state = await tab.evaluate(() => window.settled());
    assert.deepEqual(state.errors, []);
    assert.deepEqual(state.declarations, ["space-before"]);
    assert.match(state.formatting, /Local formatting/u);
    assert.deepEqual(state.masters, ["page", "page header", "page footer"]);

    // A value edited in its field.
    const styles = tab.locator("#styles");
    await styles.locator("[part=declaration] input").fill("12pt");
    await styles.locator("[part=declaration] input").press("Enter");
    state = await tab.evaluate(() => window.settled());
    assert.equal(state.sheet, "question {\n  space-before: 12pt;\n}\n");
    // Leaving the field after Enter makes no second edit.
    await styles.locator("[part=declaration] input").press("Tab");
    state = await tab.evaluate(() => window.settled());
    assert.equal(state.declarationCalls, 1);
    assert.equal(state.sheet, "question {\n  space-before: 12pt;\n}\n");

    // A property added to the rule.
    const add = styles.locator("[part=rule]").first().locator("[part=add] input");
    await add.nth(0).fill("font-weight");
    await add.nth(1).fill("bold");
    await add.nth(1).press("Enter");
    state = await tab.evaluate(() => window.settled());
    assert.equal(state.sheet, "question {\n  space-before: 12pt;\n  font-weight: bold;\n}\n");

    // A tracked override on the element alone.
    const local = styles.locator("[part=formatting] [part=add] input");
    await local.nth(0).fill("color");
    await local.nth(1).fill("$warn");
    await local.nth(1).press("Enter");
    state = await tab.evaluate(() => window.settled());
    assert.match(state.main, /override: \(color: \$warn\)/u);

    // A new page master.
    const masters = tab.locator("#masters");
    await masters.locator("input[data-key=new-master]").fill("landscape");
    await masters.getByRole("button", { name: "Add" }).last().click();
    state = await tab.evaluate(() => window.settled());
    assert.match(state.sheet, /page\.landscape \{\n {2}page-size: A4 landscape;\n\}/u);
    assert.deepEqual(state.errors, []);
    assert.equal(state.editorError, null);
  } finally {
    await browser.close();
    server.close();
  }
});
