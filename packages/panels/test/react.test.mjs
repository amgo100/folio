// The panels' React components under React 19 in Chromium: they hand
// their elements the models (and the source pane its panels and file), on
// the stand-in core of `toy.mjs`, and an unmount takes them back. React
// and ReactDOM's CommonJS builds are loaded by a small `require` over
// synchronous requests, and the packages' TypeScript with its types
// stripped. Needs Playwright and its Chromium; without them the test is
// skipped.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { existsSync, readFileSync } from "node:fs";
import { createRequire, stripTypeScriptTypes } from "node:module";
import { dirname, join, normalize } from "node:path";

const require = createRequire(import.meta.url);
let chromium = null;
try {
  const playwright = require("playwright");
  if (existsSync(playwright.chromium.executablePath())) chromium = playwright.chromium;
} catch {
  // No Playwright: skipped.
}

const here = import.meta.dirname;
const modules = dirname(dirname(require.resolve("react/package.json")));
const nm = join(here, "../../../node_modules");
const roots = {
  panels: join(here, ".."), editor: join(here, "../../editor"), viewer: join(here, "../../viewer/dist"),
  client: join(here, "../../client/dist"), modules, nm,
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

const page = `<!doctype html>
<script type="importmap">${JSON.stringify({ imports })}</script>
<script>
  // CommonJS modules of the node_modules folder, by synchronous requests.
  window.process = { env: { NODE_ENV: "development" } };
  const cache = {};
  function load(url) {
    if (cache[url]) return cache[url].exports;
    const request = new XMLHttpRequest();
    request.open("GET", url, false);
    request.send();
    if (request.status !== 200) throw new Error("no module " + url);
    const module = { exports: {} };
    cache[url] = module;
    const base = url.slice(0, url.lastIndexOf("/") + 1);
    const require = (name) => {
      if (name.startsWith(".")) return load(new URL(name.endsWith(".js") ? name : name + ".js", location.origin + base).pathname);
      const [pkg, ...rest] = name.split("/");
      return load("/modules/" + pkg + "/" + (rest.length ? rest.join("/") + ".js" : "index.js"));
    };
    new Function("module", "exports", "require", "process", request.responseText)(module, module.exports, require, window.process);
    return module.exports;
  }
  window.React = load("/modules/react/index.js");
  window.ReactDOMClient = load("/modules/react-dom/client.js");
</script>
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

function serve() {
  const server = createServer((req, res) => {
    const url = new URL(req.url, "http://127.0.0.1");
    if (url.pathname === "/") {
      res.writeHead(200, { "content-type": "text/html" });
      return res.end(page);
    }
    const [, root, ...rest] = url.pathname.split("/");
    const base = roots[root];
    const file = base && normalize(join(base, ...rest));
    if (!file || !file.startsWith(base) || !existsSync(file)) {
      res.writeHead(404);
      return res.end();
    }
    let text = readFileSync(file, "utf8");
    if (file.endsWith(".ts")) text = stripTypeScriptTypes(text);
    res.writeHead(200, { "content-type": "text/javascript" });
    res.end(text);
  });
  return new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve(server)));
}

test("the panels' React components hand their elements the models under React 19",
  { skip: !chromium && "Playwright's Chromium is not installed" }, async () => {
    const server = await serve();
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
