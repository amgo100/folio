# The compiler in WebAssembly (#1390)

The whole `folio` library built for `wasm32-unknown-unknown` and run on a
corpus project, in Node and in headless Chromium, beside the same calls
built natively (SPEC §16.1, "Renderer in WebAssembly"). A Cargo workspace
of its own, with its own lockfile, like `tests/pdf`, so that `wasm-bindgen`
stays out of the main workspace. It is not part of `scripts/check.sh`,
which only keeps the library type-checking for the target
(`cargo check -p folio --target wasm32-unknown-unknown`).

- `src/lib.rs`: `Harness`, a world built from files handed over as text and
  bytes, with the bundled fonts only (`FontSettings::isolated()`); builds summarised by an FNV-1a hash
  of their output; an edit; a live presentation stepped slide by slide.
- `script.mjs`: the measurements, the same in Node and Chromium.
- `node.mjs`: runs them in Node, or in Chromium with `--browser` (through
  the Playwright the environment provides, from a local server on
  127.0.0.1).
- `src/main.rs` (`folio-wasm-native`): the same measurements natively.

```bash
cargo install wasm-bindgen-cli --version 0.2.130 --locked   # as Cargo.toml pins
tests/wasm/build.sh
node tests/wasm/node.mjs tests/corpus/lesson             # wasm in Node
node tests/wasm/node.mjs tests/corpus/lesson --browser   # wasm in Chromium
tests/wasm/target/release/folio-wasm-native tests/corpus/lesson
```

Flags choose another project's builds: `--variant=`, `--deck=` (the
variant presented), `--source=` and `--edit=` (the text an edit appends a
number to). The defaults are the acceptance lesson's.

## What it took

Nothing in the library stops it running there:

- **Clock.** Line breaking reads a clock only for a deadline, which no
  build sets; the deadline now takes a `Clock` the host passes in
  (`layout::{Clock, Deadline, SystemClock}`), so a browser host can read
  `performance.now()` where `Instant::now` panics. No output reads it
  (§2.4).
- **Threads.** Shaping's pool (`folio_text::Cache::parallel`) is built with
  `ThreadPoolBuilder::build().ok()` and runs on the calling thread when
  there is none; rayon's global pool, which `compile_builds` uses, falls
  back to the current thread where threads are unsupported (rayon-core
  1.13). The page cache's waits on other calls' paragraphs never block
  with one thread, since no other call holds a paragraph.
- **Fonts.** The bundled fonts are compiled in, and a host passes others as
  bytes (`World::set_fonts`). The harness's world has
  `FontSettings::isolated()` (#1384): no memory-mapped font cache and no
  system-font discovery, which are only reached through
  `World::load_fonts` and `set_system_fonts` in any case.
- `getrandom`, through `zip`, imports `crypto.getRandomValues` from
  `wasm-bindgen`'s glue; the module needs that glue to instantiate.

## Measurements (14 December 2026)

The acceptance lesson (`tests/corpus/lesson`), variant `slides`, on the
cloud container's 4-core x86-64; Node 22, Chromium from Playwright; wasm
in release with debug info. Native "1 thread" is `RAYON_NUM_THREADS=1`
pinned to one core. Times in milliseconds, one run each.

| Measurement | Native, 4 threads | Native, 1 thread | wasm, Node | wasm, Chromium |
|---|---:|---:|---:|---:|
| PDF, cold | 252 | 237 | 602 | 968 |
| PPTX, cold (after the PDF) | 763 | 723 | 2,788 | 2,746 |
| PDF, unchanged | 0 | 0 | 1 | 2 |
| PDF, one-word edit (mean of 3) | 115 | 102 | 183 | 157 |
| Live deck: open | 12 | 11 | 21 | 16 |
| Live deck: all 20 slides, 49 steps | 25 | 25 | 63 | 39 |
| Live deck: slowest slide | 19 | 19 | 44 | 29 |

Every output is byte-identical across the four columns: the PDF
`20436ab662a8d555`, the PPTX `26f3d5b592baba64`, and each edit's PDF
(`dcb315a11bb6123e`, `bc657f016ff37fb5`, `5eeb8262f8d7174e`), which is what
§2.4 asks of a platform.

## Recommendation

Keep `folio-node` as the backend for hosts that have Node (D-1376-1), and
treat WebAssembly as a working second backend behind `@folio/client`: an
edit costs 1.5–1.8 times native and stepping a live deck stays within a
frame's budget per step, so a browser-only client (a hosted application,
standalone HTML presentations, #174) is practical on one thread today.
Before relying on it:

- PPTX is about 3.7 times slower than native, more than the rest; profile
  it (zip deflate and PNG encoding are the likely parts) before Office
  export runs in a browser.
- The cold PDF compile is 2.5–4 times native; a host should compile in a
  Web Worker, off the page's thread.
- The module is 280 MB with debug info; size it for shipping (`wasm-opt`,
  no debug info) when a client is built.
