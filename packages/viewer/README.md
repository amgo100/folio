# @folio/viewer

Draws Folio pages and steps from display lists in the wire format of SPEC
§12.2, with glyph and image caches. It takes lists and glyphs from any
transport and handles no keys (SPEC §12.4, #1380). Three layers:

- the headless core (`src/index.ts`): `decode`, `drawList`, `GlyphCache`,
  `ImageCache`, `PageView` and `PortTransport`, a transport over a
  `MessagePort` (`src/port.ts` documents its messages);
- the framework-free web component `<folio-page>` (`src/element.ts`), sized
  by its host, which fires `folio-painted` after each paint;
- a thin React wrapper (`src/react.ts`), which takes React as an argument.

`npm run build` compiles it with `tsc` into `dist/` and bundles the core and
the element into one classic script for `folio watch` and `folio present`,
`crates/folio-preview/src/viewer/folio-viewer.js`, which defines
`globalThis.FolioViewer` and is served before `render.js`. Commit the bundle
with the sources: `the_viewer_bundle_is_built_from_its_sources` in
`crates/folio-preview/tests/preview.rs` fails when they differ, and
`the_viewer_draws_a_step_through_a_message_port` draws a step through a
`MessagePort` in Chromium without a server (`tests/viewer-port.cjs`).
