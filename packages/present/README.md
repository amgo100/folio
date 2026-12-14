# @folio/present

A Folio presentation that a host drives (SPEC §12.4): the host draws its
own audience and presenter windows and owns the keyboard and the clock.

- `SessionController` runs in the host's core process beside
  `folio-node`'s `PresentSession`. Each window gets a `MessagePort`
  (`attachAudience`, `attachPresenter`); the controller takes the windows'
  input, hands it to the one session and sends every window its state with
  a sequence number that only goes up. Audience windows get only what the
  audience sees, and open only after the live build's leak check passes.
  The host's clock reaches the session through `tick`.
- `PresentWindow` is a window's end: it sends input (`pointer` in the
  window's own coordinates with the box it draws the slide in, keys,
  navigation, paint times) and keeps the latest state.

Drawing the step's display lists is `@folio/viewer`'s.

Plain TypeScript with erasable syntax only, so Node runs it directly.
`tsc -p tsconfig.json` type-checks it; `node --test test/*.test.mjs` runs
its tests with a stand-in core, and `cargo test -p folio-node --test it
present::` runs them and `test/addon.mjs` on the real addon.
