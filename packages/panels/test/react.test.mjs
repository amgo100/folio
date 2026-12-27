// The panels' React components under React 19 in Chromium: they hand
// their elements the models (and the source pane its panels and file), on
// the stand-in core of `toy.mjs`, and an unmount takes them back. React
// and ReactDOM's CommonJS builds are loaded by a small `require` over
// synchronous requests, and the packages' TypeScript with its types
// stripped. Needs Playwright and its Chromium; without them the test is
// skipped.

import { test } from "node:test";
import assert from "node:assert/strict";
import { join } from "node:path";

import { chromium, modules, reactGlobals, serve, sourceImports } from "../../test/browser.mjs";

const here = import.meta.dirname;
const nm = join(here, "../../../node_modules");
const roots = {
  panels: join(here, ".."), editor: join(here, "../../editor"), viewer: join(here, "../../viewer/dist"),
  client: join(here, "../../client/dist"), modules, nm,
};
const page = `<!doctype html>
<script type="importmap">${JSON.stringify({ imports: sourceImports })}</script>
${reactGlobals}
<div id="root"></div>
<script type="module">
  import { createPanels } from "/panels/src/react.ts";
  import { Panels } from "/panels/src/index.ts";
  import { EditorSession } from "@folio/editor";
  import { toyPanels } from "/panels/test/toy.mjs";
  const React = window.React;
  const { Inspector, Diagnostics, SourcePane } = createPanels(React);
  const problems = [];
  window.addEventListener("error", (e) => problems.push(String(e.message)));
  const root = window.ReactDOMClient.createRoot(document.getElementById("root"), {
    onUncaughtError: (e) => problems.push(String(e)),
    onCaughtError: (e) => problems.push(String(e)),
  });
  const { editing, panels: core } = toyPanels({ "main.fol": "#part[Find the force.]\\n\\nA TODO.\\n" });
  const session = new EditorSession(editing);
  const panels = new Panels(session, core, {}, { checkDelay: 0, caretDelay: 0 });
  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  window.test = (async () => {
    await session.open("main.fol");
    await panels.refreshAll();
    await session.select("main.fol", 7, 7);
    await panels.settled();
    React.startTransition(() => root.render(React.createElement("div", null,
      React.createElement(Inspector, { model: panels.inspector, className: "inspector" }),
      React.createElement(Diagnostics, { model: panels.diagnostics }),
      React.createElement(SourcePane, { panels, path: "main.fol", style: { height: "100px" } }))));
    await wait(100);
    const inspector = document.querySelector("folio-inspector");
    const diagnostics = document.querySelector("folio-diagnostics");
    const pane = document.querySelector("folio-source-pane");
    const out = {
      inspector: inspector.model === panels.inspector, cls: inspector.className,
      crumbs: [...inspector.shadowRoot.querySelectorAll("nav button")].map((b) => b.textContent),
      diagnostics: diagnostics.shadowRoot.querySelectorAll("[part=diagnostic]").length,
      pane: pane.editor?.state.doc.toString() ?? null,
      version: React.version,
    };
    React.startTransition(() => root.render(null));
    await wait(50);
    out.unmounted = inspector.model === null && pane.panels === null;
    out.problems = problems;
    return out;
  })();
</script>`;

test("the panels' React components hand their elements the models under React 19",
  { skip: !chromium && "Playwright's Chromium is not installed" }, async () => {
    const server = await serve(page, roots);
    const browser = await chromium.launch();
    try {
      const tab = await browser.newPage();
      const errors = [];
      tab.on("pageerror", (e) => errors.push(String(e)));
      await tab.goto(`http://127.0.0.1:${server.address().port}/`);
      const out = await tab.evaluate(() => window.test);
      assert.match(out.version, /^19\./);
      assert.equal(out.inspector, true);
      assert.equal(out.cls, "inspector");
      assert.deepEqual(out.crumbs, ["part"]);
      assert.equal(out.diagnostics, 1);
      assert.equal(out.pane, "#part[Find the force.]\n\nA TODO.\n");
      assert.equal(out.unmounted, true);
      assert.deepEqual(out.problems, []);
      assert.deepEqual(errors, []);
    } finally {
      await browser.close();
      server.close();
    }
  });
