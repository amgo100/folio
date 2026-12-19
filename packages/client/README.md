# @folio/client

A typed API to a Folio core over a `MessagePort`, the same whether the core
is the native addon (`folio-node`) or WebAssembly (SPEC §12.4, #1380).

- `serveProject(port, project)` runs on the core's end (a worker or a
  utility process) and serves an object of folio-node's `Project` shape;
  decks it returns stay there and travel as handles.
- `ProjectClient` and `DeckClient` run on the host's end: every method
  returns a promise, byte arrays are transferred, and errors arrive as
  `CoreError`. A step's lists (`DeckClient.step`) go to `@folio/viewer`.
- `serveWorker(scope, open)` is the entry of a core's worker (a Web
  Worker running the compiler as WebAssembly, a Node worker thread, a
  utility process): it serves the project `open(init)` makes on each port a
  host sends, one at a time. `openWorker(worker, init)` is the host's end
  and resolves to a `ProjectClient` (`worker.ts` documents the messages).
  The compiler as WebAssembly, `crates/folio-wasm`, exports a `Project` of
  this shape: `tests/wasm/worker.mjs` is a Web Worker that serves it, and
  `tests/wasm/browser.mjs` opens the acceptance lesson through it in
  Chromium in `scripts/check.sh` (#1390).
- `rpc.ts` is the protocol underneath (`serve`, `Connection`, `Remote`).

`npm test` compiles it and runs `test/*.test.mjs` against stand-in cores,
one of them in a worker thread; `npm run check` in the workspace root runs
it in `scripts/check.sh`; `the_client_calls_a_core_through_a_message_port` in
`crates/folio-preview/tests/preview.rs` runs the same test in
`scripts/check.sh`.
