# The compiler in WebAssembly (#1390)

The whole `folio` library built for `wasm32-unknown-unknown` and run on a
corpus project, in Node and in headless Chromium, beside the same calls
built natively (SPEC §16.1, "Renderer in WebAssembly"). A Cargo workspace
of its own, with its own lockfile, like `tests/pdf`, so that `wasm-bindgen`
stays out of the main workspace. The measurements are not part of
`scripts/check.sh`; the browser test is:

- `browser.mjs` opens the acceptance lesson and `tests/corpus/figures` in
  headless Chromium through
  `@folio/client`'s `openWorker`, on `crates/folio-wasm` (the module a host
  ships, in `@folio/client`'s project shape) in a Web Worker
  (`worker.mjs`, which serves it with `serveWorker`). Every build's output
  must have the SHA-256 of the native build in
  `crates/folio/tests/determinism/digests/`, and the lesson's deck must step
  through every slide and step, move by label and draw a thumbnail.
  `scripts/check.sh` builds the module (`crates/folio-wasm/build.sh`) and
  runs `node tests/wasm/browser.mjs crates/folio-wasm/pkg packages/client/dist`;
  it skips with a note where Playwright is missing.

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
tests/wasm/build.sh                                      # with +simd128, as crates/folio-wasm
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

## Measurements (19 December 2026)

The acceptance lesson (`tests/corpus/lesson`), variant `slides`, on the
cloud container's 4-core x86-64; Node 22, Chromium from Playwright; wasm
in release with debug info and `+simd128`. Native "1 thread" is
`RAYON_NUM_THREADS=1` pinned to one core. Times in milliseconds, one run
each.

| Measurement | Native, 4 threads | Native, 1 thread | wasm, Node | wasm, Chromium |
|---|---:|---:|---:|---:|
| PDF, cold | 241 | 246 | 579 | 775 |
| PPTX, cold (after the PDF) | 574 | 620 | 948 | 1,053 |
| PDF, unchanged | 0 | 0 | 1 | 2 |
| PDF, one-word edit (each of 3) | 121–123 | 124–131 | 156–171 | 149–179 |
| Live deck: open | 13 | 13 | 18 | 16 |
| Live deck: all 20 slides, 49 steps | 28 | 30 | 42 | 40 |
| Live deck: slowest slide | 21 | 23 | 31 | 29 |

Every output is byte-identical across the four columns: the PDF
`20436ab662a8d555`, the PPTX `5f20c596b1465231`, and each edit's PDF
(`dcb315a11bb6123e`, `bc657f016ff37fb5`, `5eeb8262f8d7174e`), which is what
§2.4 asks of a platform. (The PPTX differs from 14 December's because the
lesson's deck changed on main since.)

On 14 December a PPTX build took 3.7 times native in WebAssembly (2,746 ms
in Chromium against 723 ms). Chromium's profiler (`Profiler.start` through
Playwright's CDP session, sampling every 0.2 ms) put 87% of it in the
pictures the deck exports of its drawings and display formulas
(`office_pictures::export_box` → `folio_render::export`):

| Where | ms | Fix |
|---|---:|---|
| `raster::to_image`: demultiplying every pixel, an iterator of arrays collected into a `Vec` | 1,160 | A loop into a buffer of the final size, copying blank and opaque pixels as they are: 90 ms |
| `png` filters (`filter`, `filter_internal`), the adaptive filter trying each row five ways | 710 | `+simd128`, so they vectorise as natively: 250 ms |
| `miniz_oxide` deflate | 310 | None cheap: the same deflate natively |
| The rest: drawing the pictures, checksums, the pipeline | 460 | |

Both fixes keep every output's bytes (the browser test checks them), and
the first makes the native PPTX build faster too (723 ms to 620 ms on one
thread). A PPTX build now takes 1.5–1.7 times native, like the rest.
Deflate is what remains; a faster compression level or another filter
choice would change the outputs, and is left for a change meant to alter
them.

## Recommendation

Keep `folio-node` as the backend for hosts that have Node (D-1376-1), and
treat WebAssembly as a working second backend behind `@folio/client`: an
edit costs 1.2–1.4 times native and stepping a live deck stays within a
frame's budget per step, so a browser-only client (a hosted application,
standalone HTML presentations, #174) is practical on one thread today.
A host loads `crates/folio-wasm` in a Web Worker
and talks to it through `@folio/client` as it would to the addon
(`crates/folio-wasm/README.md`). Before relying on it:

- The cold PDF compile is 2.4–3.2 times native; a host compiles in a
  Web Worker, off the page's thread, as `serveWorker` does.
- The module is 44 MB with line tables (the harness's 280 MB with full
  debug info); size it for shipping (`wasm-opt`, no debug info) when a
  client is built.
