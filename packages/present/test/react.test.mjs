// The React `FolioSlide` under React 19 in Chromium (#1462): React 19 sets
// a custom element's prop as a property where the element has one, and
// `<folio-slide>`'s `show` is getter-only, so the wrapper must not pass
// `show` as a prop. The page renders `FolioSlide` with `show: "next"`,
// then again with `show: "current"`, through React and ReactDOM's
// CommonJS builds, loaded by a small `require` over synchronous requests,
// and the package's TypeScript with its types stripped. Needs Playwright
// and its Chromium; without them the test is skipped.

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
const roots = { present: join(here, "../src"), viewer: join(here, "../../viewer/dist"), modules };

const page = `<!doctype html>
<script type="importmap">{"imports": {
  "@folio/viewer": "/viewer/index.js", "@folio/viewer/element": "/viewer/element.js"}}</script>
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
  import { createFolioSlide } from "/present/react.ts";
  const React = window.React;
  const FolioSlide = createFolioSlide(React);
  const problems = [];
  window.addEventListener("error", (e) => problems.push(String(e.message)));
  const root = window.ReactDOMClient.createRoot(document.getElementById("root"), {
    onUncaughtError: (e) => problems.push(String(e)),
    onCaughtError: (e) => problems.push(String(e)),
  });
  const render = (show) => new Promise((resolve) => {
    React.startTransition(() => root.render(React.createElement(FolioSlide, {
      presentWindow: null, source: null, show, className: "slide", laser: true,
    })));
    setTimeout(resolve, 50);
  });
  const shown = () => {
    const el = document.querySelector("folio-slide");
    return el && { show: el.show, attribute: el.getAttribute("show"), laser: el.hasAttribute("laser"), cls: el.className };
  };
  window.test = (async () => {
    await render("next");
    const first = shown();
    await render("current");
    const second = shown();
    return { first, second, problems, version: React.version };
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

test("FolioSlide renders and updates show under React 19", { skip: !chromium && "Playwright's Chromium is not installed" }, async () => {
  const server = await serve();
  const browser = await chromium.launch();
  try {
    const tab = await browser.newPage();
    const errors = [];
    tab.on("pageerror", (e) => errors.push(String(e)));
    await tab.goto(`http://127.0.0.1:${server.address().port}/`);
    const result = await tab.evaluate(() => window.test);
    assert.match(result.version, /^19\./);
    assert.deepEqual(errors, []);
    assert.deepEqual(result.problems, []);
    assert.deepEqual(result.first, { show: "next", attribute: "next", laser: true, cls: "slide" });
    assert.deepEqual(result.second, { show: "current", attribute: "current", laser: true, cls: "slide" });
  } finally {
    await browser.close();
    server.close();
  }
});
