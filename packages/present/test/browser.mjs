// What the tests that draw in Chromium share: Playwright's Chromium, or
// null without it, and a server on 127.0.0.1 of a page, this package's
// TypeScript with its types stripped (`stripTypeScriptTypes`) and
// @folio/viewer's compiled modules.

import { createServer } from "node:http";
import { existsSync, readFileSync } from "node:fs";
import { createRequire, stripTypeScriptTypes } from "node:module";
import { join, normalize } from "node:path";

export let chromium = null;
try {
  const playwright = createRequire(import.meta.url)("playwright");
  if (existsSync(playwright.chromium.executablePath())) chromium = playwright.chromium;
} catch {
  // No Playwright: skipped.
}

const here = import.meta.dirname;
const roots = { present: join(here, "../src"), viewer: join(here, "../../viewer/dist") };

/** The import map a page needs before its modules. */
export const imports = `<script type="importmap">{"imports": {
  "@folio/viewer": "/viewer/index.js", "@folio/viewer/element": "/viewer/element.js"}}</script>`;

/** Serves `page` at `/` and the modules under `/present/` and `/viewer/`. */
export function serve(page) {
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
