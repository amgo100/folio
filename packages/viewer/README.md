# @folio/viewer

Draws Folio pages and steps from display lists in the wire format of SPEC
§12.2, with glyph and image caches. It takes lists and glyphs from any
transport and handles no keys (SPEC §12.4, #1380). Three layers:

- the headless core (`src/index.ts`): `decode`, `drawList`, `GlyphCache`,
  `ImageCache` (rasters, and figures through a loader the host gives, asked
  for again after a failure), `PageView` (one list on one canvas, keeping
  its last frame without holes), `EffectPlayer` (the effects of step
  changes and slide transitions, drawn on a canvas laid over the page's;
  `folio present` and `@folio/present` both play them with it),
  `drawThumbnail`, the span map of a list
  (`spanMap`, read from its bytes when first asked for, or `withSpans`, sent
  alone), hit-testing (`hitTest`, `sourceAt`, `areasOf`: what a point of a
  page shows and its source node, as the core's `DisplayList::hit` and the
  preview's click find them) and `PortTransport`, a transport over a
  `MessagePort` (`src/port.ts` documents its messages);
- the framework-free web component `<folio-page>` (`src/element.ts`), sized
  by its host, which fires `folio-painted` after each paint (its detail
  what was drawn and `time`, when the canvas was drawn), paints at once
  for a host that shows a list from its own frame callback (`paintNow`)
  and hit-tests points of the viewport (`hitTest`, `sourceAt`);
- a thin React wrapper (`src/react.ts`), which takes React as an argument.

`folio watch`'s viewer and `folio present`'s windows draw every page through
`PageView` and `ImageCache` (`render.js`).

`npm run build` compiles it with `tsc` into `dist/` and bundles the core and
the element into one classic script for `folio watch` and `folio present`,
`crates/folio-preview/src/viewer/folio-viewer.js`, which defines
`globalThis.FolioViewer` and is served before `render.js`. Commit the bundle
with the sources: `the_viewer_bundle_is_built_from_its_sources` in
`crates/folio-preview/tests/preview.rs` fails when they differ, and
`the_viewer_draws_a_step_through_a_message_port` draws a step through a
`MessagePort` in Chromium without a server, hit-tests it and draws its
thumbnail (`tests/viewer-port.cjs`); `the_viewer_hit_tests_as_the_core_does`
compares `hitTest` and `sourceAt` with the core on the acceptance exam's
pages. `npm run check` (which `scripts/check.sh` runs for the workspace)
type-checks it, checks the bundle and runs `test/*.test.mjs`.
