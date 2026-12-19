// The React `FolioEditor` under React 19 in Chromium: it hands the element
// its session, a click and a key reach the session's core (the stand-in
// core of `toy.mjs`, here on the page's thread), and `onEdit` hears the
// editing event. React and ReactDOM's CommonJS builds are loaded by a
// small `require` over synchronous requests, and the package's TypeScript
// with its types stripped. Needs Playwright and its Chromium; without them
// the test is skipped.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { readFileSync } from "node:fs";
import { createRequire, stripTypeScriptTypes } from "node:module";
import { dirname, join, normalize } from "node:path";

const require = createRequire(import.meta.url);
let chromium = null;
try {
  const playwright = require("playwright");
  if (require("node:fs").existsSync(playwright.chromium.executablePath())) chromium = playwright.chromium;
} catch {
  // No Playwright: skipped.
}

const here = import.meta.dirname;
const modules = dirname(dirname(require.resolve("react/package.json")));
const roots = {
  editor: join(here, "../src"), test: here, viewer: join(here, "../../viewer/dist"),
  client: join(here, "../../client/dist"), modules,
};

const page = `<!doctype html>
<script type="importmap">{"imports": {
  "@folio/viewer": "/viewer/index.js", "@folio/viewer/element": "/viewer/element.js",
  "@folio/client": "/client/index.js"}}</script>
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
<style>body { margin: 0 } folio-editor { width: 600px }</style>
<div id="root"></div>
<script type="module">
  import { createFolioEditor } from "/editor/react.ts";
  import { EditorSession } from "/editor/session.ts";
  import { toyCore } from "/test/toy.mjs";
  const React = window.React;
  const FolioEditor = createFolioEditor(React);
  const problems = [];
  window.edits = [];
  window.addEventListener("error", (e) => problems.push(String(e.message)));
  const root = window.ReactDOMClient.createRoot(document.getElementById("root"), {
    onUncaughtError: (e) => problems.push(String(e)),
    onCaughtError: (e) => problems.push(String(e)),
  });
  const core = toyCore({ "main.fol": "Folio\\n" });
  const session = new EditorSession(core);
  window.session = session;
  window.test = (async () => {
    await session.open("main.fol");
    await new Promise((resolve) => {
      React.startTransition(() => root.render(React.createElement(FolioEditor, {
        session, className: "editor", onEdit: (event) => window.edits.push(event),
      })));
      setTimeout(resolve, 50);
    });
    const el = document.querySelector("folio-editor");
    return { same: el.session === session, cls: el.className, problems, version: React.version };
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
    if (!file || !file.startsWith(base)) {
      res.writeHead(404);
      return res.end();
    }
    try {
      let text = readFileSync(file, "utf8");
      if (file.endsWith(".ts")) text = stripTypeScriptTypes(text);
      res.writeHead(200, { "content-type": "text/javascript" });
      res.end(text);
    } catch {
      res.writeHead(404);
      res.end();
    }
  });
  return new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve(server)));
}

test("FolioEditor hands its element the session and reports edits under React 19",
  { skip: !chromium && "Playwright's Chromium is not installed" }, async () => {
    const server = await serve();
    const browser = await chromium.launch();
    try {
      const tab = await browser.newPage();
      const errors = [];
      tab.on("pageerror", (e) => errors.push(String(e)));
      await tab.goto(`http://127.0.0.1:${server.address().port}/`);
      tab.on("console", (m) => errors.push(m.text()));
      const result = await tab.evaluate(() => window.test);
      if (!result) assert.fail(errors.join("\n"));
      assert.match(result.version, /^19\./);
      assert.deepEqual(result.problems, []);
      assert.deepEqual({ same: result.same, cls: result.cls }, { same: true, cls: "editor" });
      const box = await tab.locator("folio-editor").boundingBox();
      // Past the end of "Folio", drawn 2 px a point.
      await tab.mouse.click(box.x + 2 * 80, box.y + 2 * 17);
      await tab.keyboard.type("!");
      const after = await tab.evaluate(async () => {
        await window.session.settled();
        return { text: window.session.text("main.fol"), edits: window.edits.length };
      });
      assert.deepEqual(after, { text: "Folio!\n", edits: 1 });
      assert.deepEqual(errors, []);
    } finally {
      await browser.close();
      server.close();
    }
  });
