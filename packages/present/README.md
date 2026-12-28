# @folio/present

A Folio presentation that a host drives (SPEC §12.4): the host draws its
own audience and presenter windows and owns the keyboard and the clock.

- `SessionController` runs in the host's core process beside
  `folio-node`'s `PresentSession`. Each window gets a `MessagePort`
  (`attachAudience`, `attachPresenter`); the controller takes the windows'
  input, hands it to the one session and sends every window its state with
  a sequence number that only goes up. Audience windows get only what the
  audience sees, and open only after the live build's leak check passes.
  The host's clock reaches the session through `tick`, which a host may call
  for every frame: it sends a state only where more than the time changed
  (a presenter's running clock comes once a second).
  Beside the session's state, every window is sent the screen (`blank`, and
  the presenter's pointer, `laser`, in points of the slide) and presenters
  the presentation's clock (`elapsed` on the host's clock, `running`),
  which starts at the first move, as `folio present`'s does.
- `PresentWindow` is a window's end: it sends input (`pointer` in the
  window's own coordinates with the box it draws the slide in, keys,
  navigation, `blank`, `laser`, `clock`, paint times) and keeps the latest
  state, with what comes only where it is new: the `step`, the slide's
  `effects`, the page painted for its elements' views (`paintedList`) and
  the files of the pictures that the lists name (`pictures`), each sent once.
  A window that draws the lists itself decodes them with @folio/viewer's
  `decode(list, window.pictures)`.
- The controller asks the core for lists that name their pictures
  (`step(slide, step, true)`, `painted(true)`, `picture(id)`; host API
  0.2.67). A host that wraps the session passes the argument on and offers
  `picture`; without either, lists hold their pictures and are sent whole.
- A place is `{ slide, step, part }`: `part` is the page of the step, from
  0, for a slide longer than its page. A window draws `lists[part]` of its
  step. `goTo` takes a `part` too; `LAST_PART` asks for a step's last page.
- `<folio-slide>` (`./element`, for browsers and bundlers) shows a
  window's place, or a presenter's next one (`show="next"`), drawn by
  @folio/viewer's `<folio-page>`, with the blank screen and the pointer
  over it. When the deck moves to the next place it plays the step's
  effects or the slide's transition, as `folio present` does (SPEC §11.4):
  the controller sends a slide's `effects` once, and `forward` with such a
  move. A window that joins, a jump and a step back show the place at once,
  with what `grow` holds enlarged on that step.
  A host that goes on by `goTo` and may pass over places, such as one that
  moves by the pages of the deck's PDF, sends `forward: true` with it: the
  move then plays like one to the next place. It is ignored on a move back,
  and by a controller from before it.
  A `folio-effect` event (`EFFECT_EVENT`) reports each play's start, frames
  and end. With `interactive` its pointer input goes to the slide's
  elements, with `laser` it moves the pointer. It reports its paint times
  and handles no keys. `./react` wraps it for React (`createFolioSlide`,
  which takes React as an argument).

Plain TypeScript with erasable syntax only, so Node runs it directly.
`tsc -p tsconfig.json` type-checks it; `node --test test/*.test.mjs` runs
its tests with a stand-in core (`test/element.test.mjs` in Chromium through
Playwright, skipped without it), `npm run check` in the workspace root runs
both in `scripts/check.sh`, and `cargo test -p folio-node --test it
present::` runs them, `test/addon.mjs`, `test/effects.mjs`, which plays
the acceptance lesson's effects in two windows, and `test/pictures.mjs`,
which counts the bytes sent for a large picture beside a slider, on the
real addon.
