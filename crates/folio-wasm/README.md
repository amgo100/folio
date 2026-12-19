# folio-wasm

Folio's compiler as a WebAssembly module for hosts without Node: a web
application, or standalone HTML presentations (SPEC §12.4, §16.1; #1390).
It is `folio-node`'s host API (`folio_node::host`) without its N-API
bindings (`default-features = false`), exported through wasm-bindgen in the
shape `@folio/client` describes (`ProjectLike` and `DeckLike` in
`packages/client/src/project.ts`): `new Project(manifest, lockfile)`, the
same methods and getters as the addon's `Project` and `Deck`, bytes as
`Uint8Array`s, structured answers as plain objects and errors as `Error`s.
The addon's asynchronous calls (`compileAsync` and the rest) are left out:
in a worker every call is already off the page's thread.

A workspace of its own, with its own lockfile, so that wasm-bindgen stays
out of the main workspace (as `tests/wasm`).

## Building

```bash
cargo install wasm-bindgen-cli --version 0.2.130 --locked   # as Cargo.toml pins
crates/folio-wasm/build.sh      # pkg/folio_wasm.js and pkg/folio_wasm_bg.wasm
```

`build.sh` builds in release with WebAssembly's 128-bit SIMD
(`+simd128`), which every current browser and Node run; the outputs are
the same bytes as without it (`third_party/README.md` says why), and a
PPTX build takes half the time. The
module is about 44 MB with line tables; `wasm-opt` and no debug
information shrink it for shipping.

## Serving it from a Web Worker

The worker instantiates the module and serves a `Project` with
`@folio/client`'s `serveWorker`; the host opens it with `openWorker` and
gets a `ProjectClient`, as it would for the native addon:

```js
// worker.js, started with new Worker(url, { type: "module" })
import init, { Project } from "./pkg/folio_wasm.js";
import { serveWorker } from "@folio/client";

const ready = init();
serveWorker(self, async ({ manifest, lockfile, sources, files }) => {
  await ready;
  const project = new Project(manifest, lockfile ?? null);
  for (const [path, text] of sources) project.setSource(path, text);
  for (const [path, bytes] of files) project.setFile(path, bytes);
  return project;
});
```

```js
// the host
import { openWorker } from "@folio/client";
const project = await openWorker(new Worker("worker.js", { type: "module" }), init);
const built = await project.compile("pdf", "slides");
```

`tests/wasm/worker.mjs` is that worker, and `tests/wasm/browser.mjs`,
which `scripts/check.sh` runs, opens the acceptance lesson and
`tests/corpus/figures` through it in headless Chromium: every build's
output must have the SHA-256 the determinism test records for the native
build, and the lesson's deck must step through every slide, move by label
and draw a thumbnail.

The module runs on one thread. There are no system fonts and no font
cache: the bundled fonts are compiled in, and a project's own come as
bytes (`setFonts`).
