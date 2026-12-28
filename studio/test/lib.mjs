// Lets Node load the renderer's modules: `scripts/build.mjs` writes their
// imports of the packages as `/lib/…`, a path of the app's own scheme,
// which is `dist/renderer/lib`. Loaded before the tests (`node --import`).

import { registerHooks } from "node:module";

const renderer = new URL("../dist/renderer/", import.meta.url);

registerHooks({
  resolve(specifier, context, next) {
    const own = specifier.startsWith("/lib/") && context.parentURL?.startsWith(renderer.href);
    return next(own ? new URL(`.${specifier}`, renderer).href : specifier, context);
  },
});
