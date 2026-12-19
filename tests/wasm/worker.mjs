// The core's worker for the browser test (browser.mjs): the compiler built
// for WebAssembly (`crates/folio-wasm`) served with @folio/client's
// `serveWorker`, as a host serves it from a Web Worker (SPEC §12.4). The
// test's server maps `/pkg/` to the module's web build and `/client/` to
// @folio/client's `dist`.
//
// `init` is `{ manifest, lockfile, sources, files, fonts }`: the manifest's
// and lockfile's text, `[path, text]` pairs, `[path, Uint8Array]` pairs and
// the project's fonts as `{ path, bytes }`.
import init, { Project } from '/pkg/folio_wasm.js';
import { serveWorker } from '/client/index.js';

// Instantiated once; `serveWorker` listens from the first message, before
// the module is ready, and each open waits for it.
const ready = init();
serveWorker(self, async (project) => {
  await ready;
  const p = new Project(project.manifest, project.lockfile ?? null);
  for (const [path, text] of project.sources ?? []) p.setSource(path, text);
  for (const [path, bytes] of project.files ?? []) p.setFile(path, bytes);
  if (project.fonts?.length) p.setFonts(project.fonts);
  return p;
});
