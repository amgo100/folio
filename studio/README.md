# Folio Studio

The desktop editor of SPEC §12.4, built with Electron: a thin shell over the
core process and the shared modules (`@folio/client`, `@folio/viewer`; the
editing modules `@folio/editor` and `@folio/panels` join it as they land).
This first part opens a project and shows its pages (#145, #140).

Three processes:

- **Main** (`src/main/`): windows and menus, the project folder (read once,
  watched, and written when the core saves), and the app's own scheme,
  `folio-studio://app/`, which serves the renderer's page and the shared
  modules from the build. It gives each window's renderer a `MessagePort` to
  the core process.
- **Core** (`src/core/`): an Electron utility process that loads the native
  addon (`folio-node`), opens the project from the files the main process
  sends (`Project.open` over a store in memory), keeps an `Editor` of its
  buffers and lays each variant's pages out (`Project.pages`). It serves
  each renderer with `@folio/client`'s `serve`: the document and its page
  lists, glyphs, fonts and figures, transactions, undo, redo and save, and a
  call that waits for the next change. Saves go to the main process, which
  writes the file; when the watcher reports it back, the editor knows its
  own write (SPEC §12.4's saving rules).
- **Renderer** (`src/renderer/`): the pages, each drawn by `@folio/viewer`'s
  `PageView` from the core's display lists and glyph masks, the variant
  switcher and the build's diagnostics. It runs sandboxed, without Node.

Security: context isolation, a sandboxed renderer without Node integration
(and the operating system's sandbox for every renderer, unless Chromium is
started with `--no-sandbox`), a strict content security policy on the page
and on every answer of the app's scheme (no inline script, no eval, no
network), every request off the app's scheme cancelled, every permission
denied, no navigation away, no new windows and no `<webview>`; links to the
web open in the system browser. The smoke test checks each in a running
window.

## Running it

The core needs the addon: set `FOLIO_NODE_ADDON` to the path of a
`folio.node` (the `cdylib` of `crates/folio-node`, renamed), or install the
prebuilt `@folio/node` package (`docs/addon.md`).

```bash
npm ci && npm run check                   # in the repository root: builds Studio too
node node_modules/electron/install.js     # Electron's binary, once
cargo build --release -p folio-node
cp target/release/libfolio_node.so /tmp/folio.node   # .dylib on macOS, folio_node.dll on Windows
FOLIO_NODE_ADDON=/tmp/folio.node npx electron studio tests/corpus/acceptance
```

## Tests

- `npm run check` (in `scripts/check.sh`) builds Studio and runs
  `test/*.test.mjs`: the core process's state against a stand-in addon, the
  security settings, the app's scheme and the project folder.
- The smoke test (`src/main/smoke.ts`) runs in Electron: it copies a project
  to a temporary folder, opens it, checks the security settings in the
  window, waits for page 1 to be drawn exactly with ink on it, types ten
  characters through the core and times them to the pixels, undoes them,
  saves, and changes the file on disk to see the watcher bring it to the
  page. It prints a JSON report.

  ```bash
  FOLIO_NODE_ADDON=/tmp/folio.node xvfb-run -a node_modules/electron/dist/electron \
      studio/dist/main/smoke.js tests/corpus/acceptance exam [--screenshot page1.png]
  ```

  `cargo test -p folio-node --test it studio::` runs it on the acceptance
  exam with the addon the test build made, under `xvfb-run` where Linux has
  no display, and with `--no-sandbox` as root; it is skipped where Electron
  or Studio's build is missing. `scripts/check.sh` installs Electron's
  binary for it.
