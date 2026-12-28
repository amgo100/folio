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
import { join } from "node:path";

import { chromium, modules, reactGlobals, serve } from "../../test/browser.mjs";

const here = import.meta.dirname;
const roots = { present: join(here, "../src"), viewer: join(here, "../../viewer/dist"), modules };

const page = `<!doctype html>
<script type="importmap">{"imports": {
  "@folio/viewer": "/viewer/index.js", "@folio/viewer/element": "/viewer/element.js"}}</script>
${reactGlobals}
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

test("FolioSlide renders and updates show under React 19", { skip: !chromium && "Playwright's Chromium is not installed" }, async () => {
  const server = await serve(page, roots);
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
