// What the tests that draw in Chromium share: Playwright's Chromium, or
// null without it, and a server on 127.0.0.1 of a page, this package's
// TypeScript with its types stripped (`stripTypeScriptTypes`) and
// @folio/viewer's compiled modules.

import { join } from "node:path";

import { chromium, serve as serveRoots } from "../../test/browser.mjs";

export { chromium };

const here = import.meta.dirname;
const roots = { present: join(here, "../src"), viewer: join(here, "../../viewer/dist") };

/** The import map a page needs before its modules. */
export const imports = `<script type="importmap">{"imports": {
  "@folio/viewer": "/viewer/index.js", "@folio/viewer/element": "/viewer/element.js"}}</script>`;

/** Serves `page` at `/` and the modules under `/present/` and `/viewer/`. */
export const serve = (page) => serveRoots(page, roots);
