// What the packages' tests that draw in Chromium share: Playwright's
// Chromium, or null without it, a server on 127.0.0.1 of a page and of the
// packages' modules, and the scripts that give a page React and the packages
// that the sources import by name.

import { createServer } from "node:http";
import { existsSync, readFileSync } from "node:fs";
import { createRequire, stripTypeScriptTypes } from "node:module";
import { dirname, join, normalize } from "node:path";

const require = createRequire(import.meta.url);

export let chromium = null;
try {
  const playwright = require("playwright");
  if (existsSync(playwright.chromium.executablePath())) chromium = playwright.chromium;
} catch {
  // No Playwright: skipped.
}

/**
 * Serves `page` at `/` and the files of each folder of `roots` under its
 * name, TypeScript with its types stripped (`stripTypeScriptTypes`). `bare`
 * lists module names to replace after `from`, each with its replacement, both
 * quoted, for modules a worker loads: an import map does not reach it.
 */
export function serve(page, roots, { bare = [] } = {}) {
  const server = createServer((req, res) => {
    const url = new URL(req.url, "http://127.0.0.1");
    if (url.pathname === "/") {
      res.writeHead(200, { "content-type": "text/html" });
      return res.end(page);
    }
    const [, root, ...rest] = url.pathname.split("/");
    const base = roots[root];
    const file = base && normalize(join(base, ...rest));
    let text;
    try {
      if (file?.startsWith(base)) text = readFileSync(file, "utf8");
    } catch {
      // Not a file: answered as missing.
    }
    if (text === undefined) {
      res.writeHead(404);
      return res.end();
    }
    if (file.endsWith(".ts")) text = stripTypeScriptTypes(text);
    for (const [from, to] of bare) text = text.replaceAll(`from ${from}`, `from ${to}`);
    res.writeHead(200, { "content-type": "text/javascript" });
    res.end(text);
  });
  return new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve(server)));
}

/** The folder of node modules that holds React, the root `modules` that {@link reactGlobals} reads. */
export const modules = dirname(dirname(require.resolve("react/package.json")));

/** Scripts that set `window.React` and `window.ReactDOMClient` from the root `modules`. */
export const reactGlobals = `<script>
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
</script>`;

const cm = (name, file = "dist/index.js") => [name, `/nm/${name}/${file}`];
/**
 * The import map of a page that loads `@folio/panels`' sources, from the
 * roots `editor`, `client`, `viewer` and `nm` (the node modules).
 */
export const sourceImports = Object.fromEntries([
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
