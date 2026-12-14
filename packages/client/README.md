# @folio/client

A typed API to a Folio core over a `MessagePort`, the same whether the core
is the native addon (`folio-node`) or WebAssembly (SPEC §12.4, #1380).

- `serveProject(port, project)` runs on the core's end (a worker or a
  utility process) and serves an object of folio-node's `Project` shape;
  decks it returns stay there and travel as handles.
- `ProjectClient` and `DeckClient` run on the host's end: every method
  returns a promise, byte arrays are transferred, and errors arrive as
  `CoreError`. A step's lists (`DeckClient.step`) go to `@folio/viewer`.
- `rpc.ts` is the protocol underneath (`serve`, `Connection`, `Remote`).

`npm test` compiles it and runs `test/client.test.mjs` against a stand-in
core; `the_client_calls_a_core_through_a_message_port` in
`crates/folio-preview/tests/preview.rs` runs the same test in
`scripts/check.sh`.
