// The panels' web components in Chromium on the stand-in core
// (`toy.mjs`): the variant switcher, diagnostics, inspector, style panel,
// insert menu and step strip drawing their models and making their edits,
// and the source pane (CodeMirror) kept in step with the session both
// ways, with completion from the core. The page loads the packages'
// TypeScript with its types stripped, CodeMirror from node_modules and
// @folio/viewer's and @folio/client's compiled modules, from a server on
// 127.0.0.1. Needs Playwright and its Chromium; without them the test is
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

const MAIN = "#question(marks: 3)[\n#part[Find the force.]\n]\n\nA TODO here.\n";

const page = `<!doctype html>
<script type="importmap">${JSON.stringify({ imports })}</script>
<style>body { margin: 0; font: 14px sans-serif; --folio-panel-accent: #c00 } folio-source-pane { height: 200px }</style>
<folio-build-switcher id="builds"></folio-build-switcher>
<folio-diagnostics id="diagnostics"></folio-diagnostics>
<folio-inspector id="inspector"></folio-inspector>
<folio-style-panel id="styles"></folio-style-panel>
<folio-insert-menu id="insert"></folio-insert-menu>
<folio-step-strip id="steps"></folio-step-strip>
<folio-source-pane id="source"></folio-source-pane>
<script type="module">
  import { EditorSession } from "@folio/editor";
  import { Panels } from "/panels/src/index.ts";
  import { definePanels } from "/panels/src/element.ts";
  import { toyPanels } from "/panels/test/toy.mjs";
  definePanels();
  const { editing, panels: core } = toyPanels({ "main.fol": ${JSON.stringify(MAIN)}, "main.fsty": "question { space-before: 6pt; }\\n", "crlf.fol": "First\\r\\nSecond\\r\\n" });
  // A form as API 0.2.11 gives it: a question's marks as a spinner.
  core.inspectorForm = async (build, path, byte, end) => {
    const found = await core.inspect(build, path, byte, end);
    if (!found) return null;
    const fields = found.fields.filter((f) => f.type !== "universal").map((f) => ({
      ...f, label: f.name === "marks" ? "Marks" : f.name, help: f.name === "marks" ? "Whole marks." : null,
      widget: f.name === "marks" ? { kind: "number", spinner: true, min: 0, max: null, step: 1 } : { kind: "source" },
    }));
    return { fields, handles: [], grid: null };
  };
  const session = new EditorSession(editing);
  window.errors = [];
  session.onError = (e) => window.errors.push(String(e));
  const panels = new Panels(session, core, { variant: "paper" }, { checkDelay: 0, caretDelay: 0 });
  panels.subscribe((e) => { if (e.kind === "error") window.errors.push(String(e.error)); });
  window.session = session;
  window.panels = panels;
  const $ = (id) => document.getElementById(id);
  $("builds").model = panels.builds;
  $("diagnostics").model = panels.diagnostics;
  $("inspector").model = panels.inspector;
  $("styles").model = panels.styles;
  $("insert").model = panels.insert;
  $("steps").model = panels.steps;
  window.settled = async () => {
    await session.settled();
    await panels.settled();
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    const shadow = (id) => $(id).shadowRoot;
    return {
      text: session.text("main.fol"),
      core: editing.files.get("main.fol"),
      pane: $("source").editor?.state.sliceDoc() ?? null,
      paneSelection: (() => { const s = $("source").editor?.state.selection.main; return s ? [s.from, s.to] : null; })(),
      diagnostics: [...shadow("diagnostics").querySelectorAll("[part=diagnostic]")].map((b) => b.textContent),
      crumbs: [...shadow("inspector").querySelectorAll("nav button")].map((b) => b.textContent),
      properties: [...shadow("styles").querySelectorAll("[part=property]")].map((p) => p.textContent),
      items: [...shadow("insert").querySelectorAll("[part=item]")].map((b) => b.dataset.name),
      variant: shadow("builds").querySelector("[part=variant]").value,
      errors: window.errors,
    };
  };
  window.ready = (async () => {
    await session.open("main.fol");
    await panels.refreshAll();
    $("source").panels = panels;
    await $("source").open("main.fol");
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

const offset = (text, needle) => new TextEncoder().encode(text.slice(0, text.indexOf(needle))).length;

test("the panels draw their models, make their edits, and the source pane edits with the session", { skip: !chromium }, async () => {
  const server = serveFiles();
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const browser = await chromium.launch();
  try {
    const tab = await browser.newPage();
    const errors = [];
    tab.on("pageerror", (e) => errors.push(e));
    tab.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
    await tab.goto(`http://127.0.0.1:${server.address().port}/`);
    assert.equal(await tab.evaluate(() => window.ready), true);
    const settled = () => tab.evaluate(() => window.settled());
    let s = await settled();
    assert.equal(s.pane, MAIN, "the pane shows the buffer");
    assert.deepEqual(s.diagnostics.length, 1);
    assert.deepEqual(s.items, ["question", "part", "slide", "link", "strong"]);

    // The caret in the part: the breadcrumb and the style follow.
    await tab.evaluate((at) => window.session.select("main.fol", at, at), offset(MAIN, "Find"));
    s = await settled();
    assert.deepEqual(s.crumbs, ["question", "part"]);
    assert.equal(s.properties.length, 1);
    assert.match(s.properties[0], /space-before6pt/);

    // The breadcrumb's question, then its marks set in the inspector.
    await tab.locator("#inspector nav button", { hasText: "question" }).click();
    s = await settled();
    const marks = tab.locator("#inspector #field-marks");
    assert.equal(await marks.inputValue(), "3");
    await marks.fill("7");
    await marks.press("Enter");
    s = await settled();
    assert.ok(s.core.startsWith("#question(marks: 7)["), s.core);
    assert.equal(s.text, s.core);
    assert.equal(s.pane, s.core, "the pane took the inspector's edit");
    // The spinner's buttons step the marks, labelled and explained.
    assert.equal(await tab.locator("#inspector label[for=field-marks]").textContent(), "Marks");
    assert.equal(await tab.locator("#inspector .help").textContent(), "Whole marks.");
    await tab.locator("#inspector button[aria-label='Increase Marks']").click();
    s = await settled();
    assert.ok(s.core.startsWith("#question(marks: 8)["), s.core);
    await tab.locator("#inspector button[aria-label='Decrease Marks']").click();
    s = await settled();
    assert.ok(s.core.startsWith("#question(marks: 7)["), s.core);

    // Typing in the source pane reaches the session and the core.
    await tab.locator("#source .cm-content").click();
    await tab.keyboard.press("Control+End");
    await tab.keyboard.type("Typed in the pane.");
    s = await settled();
    assert.ok(s.core.endsWith("A TODO here.\nTyped in the pane."), s.core);
    assert.equal(s.text, s.core);
    assert.equal(s.pane, s.core);

    // Completion from the core, accepted with Enter.
    await tab.keyboard.type(" #qu");
    await tab.locator("#source .cm-tooltip-autocomplete").waitFor();
    await tab.keyboard.press("Enter");
    s = await settled();
    assert.ok(s.core.endsWith("Typed in the pane. #question"), s.core);
    assert.equal(s.pane, s.core);

    // An edit made elsewhere comes into the pane, and undo of the pane's own.
    await tab.evaluate(() => window.session.edit("main.fol", "Elsewhere", [{ op: "editSource", range: { start: 0, end: 0 }, text: "= Title\n\n" }]));
    s = await settled();
    assert.ok(s.pane.startsWith("= Title\n\n#question(marks: 7)["));
    assert.equal(s.pane, s.core);

    // The insert menu: filtered as typed, Enter inserts the first.
    await tab.evaluate((at) => window.session.select("main.fol", at, at), offset("= Title\n\n", "") + 0);
    const search = tab.locator("#insert input[type=search]");
    await search.fill("str");
    s = await settled();
    assert.deepEqual(s.items, ["strong"]);
    await search.press("Enter");
    s = await settled();
    assert.ok(s.core.startsWith("#strong[]= Title"), s.core);
    assert.equal(s.pane, s.core);

    // A click on a diagnostic selects it in the pane too.
    await tab.locator("#diagnostics [part=diagnostic]").first().click();
    s = await settled();
    const todo = s.core.indexOf("TODO");
    assert.deepEqual(s.paneSelection, [todo, todo + 4]);

    // Another variant from the switcher: its diagnostics.
    await tab.locator("#builds select[part=variant]").selectOption("scheme");
    s = await settled();
    assert.equal(s.variant, "scheme");
    assert.ok(s.diagnostics.some((d) => d.includes("the scheme fails")), s.diagnostics.join("|"));

    // A file with Windows line breaks: typed where the caret is.
    await tab.evaluate(() => document.getElementById("source").open("crlf.fol"));
    await tab.locator("#source .cm-line", { hasText: "Second" }).click();
    await tab.keyboard.press("Home");
    await tab.keyboard.type("The ");
    s = await settled();
    const crlf = await tab.evaluate(() => [window.session.text("crlf.fol"), document.getElementById("source").editor.state.sliceDoc()]);
    assert.deepEqual(crlf, ["First\r\nThe Second\r\n", "First\r\nThe Second\r\n"]);

    assert.deepEqual(s.errors, []);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    server.close();
  }
});
