# Folio Studio

The desktop editor of SPEC §12.4, built with Electron: a thin shell over the
core process and the shared modules (`@folio/client`, `@folio/viewer`,
`@folio/editor` and `@folio/panels`). A window edits a project in place
(#145, #140): the pages of the build chosen in `@folio/editor`'s page
editor, with the build switcher, step strip, inspector, style panel, style
editor, master editor, diagnostics and source pane of `@folio/panels` beside
them. The style and master editors (#152) change stylesheets through the
window's session, so their edits are undone, saved and shared with other
windows as typing is. A view switcher shows the build's pages, a deck's
slides (its live build) or the variant's Word outline (#153), and a second
page editor shows another variant beside the first, on its own port to the
core, both editing the same buffers. Compare (#1570) heads each pane with
its variant, in the variant's colour, and the page in view, scrolls the
panes together unless *Scroll together* is off, and selects in the first
pane what is selected in the second, so the source follows it. The Slides
view lists a deck's slides as thumbnails in the navigator with the step
cards of the slide in view over the pages, and the Word outline view shows
the outline in place of the pages (`src/renderer/views.ts`). A right-click on the pages offers
*Edit source*, which opens the source pane where the text is written or
the call that made it, and go-to-definition shows an element's schema page
where no file declares it (#157).

Every action is in the command palette (*Ctrl+Shift+P*, or *View → Command
Palette…*), with its shortcut where it has one: the menus' commands, the
views, each build to edit or export and each variant to show beside.
*File → Export…* (*Ctrl+E*, or *Export* in the title bar) opens the export
dialog (#1571): every build but the live one as a checklist of variants'
targets and versions, kept for the project, each with where `[output]
path` writes it and its last state. The files ticked are built one at a
time in the core with Studio's compiler, and the dialog then shows the
leak check's answer and each Word and PowerPoint file's export report;
the status bar keeps the last leak check. *File → Export All Builds*
writes every build at once. Where the project pins another compiler
version, a notice in the toolbar and the dialog says so.
Screen readers read the page in view through its accessible mirror, a
document of the page's headings, paragraphs, lists, tables, figures and
formulas in reading order, built from the semantic tree (#158).

*View → Present* (*F5*) presents the slides of the variant the window
shows (#154), from the slide at the page caret (#1571): a presenter window with the current and next step, the
speaker notes, the clock, the blank screen and the pointer, and an
audience window, full screen on a second display where there is one. The
core process runs one `folio-node` `PresentSession` driven by
`@folio/present`'s `SessionController` (`src/core/present.ts`), ticked 60
times a second; an edit made while presenting opens the deck again, the
windows staying on their step. Arrows, Page Up and Down, Space and Enter
move through the deck (or go to a slider or choice with the keyboard),
Tab moves between its controls, B blanks the screen, S presses the start
key, and Escape ends the presentation. The core loads `@folio/present`'s
controller from a copy the build strips of its types
(`scripts/build.mjs`).

Studio keeps a log of every touch of source (#160): an edit typed in the
source pane (a run of typing counts once), *Edit source* taken from the
pages, and an inspector field written as source because no widget can show
its value. The toolbar counts them (*Source touched N×*, with the log as
its tooltip), and the palette clears the log; another project starts a
log of its own. S2's exit check is that the acceptance exam and lesson
are written with none.

*New project…* (File menu, Ctrl+N, the toolbar or the palette) offers the
templates of `folio new` (`folio::templates`, folio-node's `templates()`),
asks for a folder, writes the template there as `folio new` does (nothing
when the folder holds a `folio.toml` or a file the template writes) and
opens it.

*Project Settings…* (File menu, palette) shows `folio.toml` as a form: the
language, stylesheets, switches with their values, variants with their
targets and a value for each switch, numbering groups and output
(folio-node's `Project.settings()` and `editSettings`, through
`folio::manifest_edit`, which keeps the file's comments and layout). Each
change is written to the folder at once, not as an undo step, and every
window reads its builds again; a change the manifest's rules refuse is
shown in the dialog and nothing is written.

*Insert > Image…* asks for an image, its description (alt text, required)
and an optional caption, writes the file under `assets/` (its name made
safe for a path, numbered where it is taken) and inserts
`#figure(caption: [..])[#image("assets/..", alt: "..")]` after the caret's
block. *Insert > Data File…* writes a CSV, JSON, YAML or TOML file there
too, for plots and scripts to read.

*File > Document Properties…* shows the document's title and subject,
the fields of the entry file's `#doc(..)` call, and writes those changed,
or the call at the top of the file where there is none. The insert menu
offers components' aggregates too, such as `#exam.total-marks()`.

*Insert > Table…* inserts a grid of empty pipe rows after the caret's
block, its first row a header where asked, the caret in its first cell;
*Format > Table* then adds and takes away rows and columns, and Tab and
Shift+Tab go from cell to cell.

`e2e/exam-by-ui.test.mjs` writes the acceptance exam's constructs from a
new project without opening the source, and checks that the touch log
stays empty.

*Insert > Label for This Element…* names, renames or removes the label of
the element at the caret (the element that holds it, where the caret is in
a plain paragraph): after a call, at the end of a heading's line or of a
list item's first line. *Insert > Cross-Reference…* lists the labels the
build resolves with their numbers (`Project.labels`), filtered as you type,
and writes a reference to the one chosen at the caret: `@label` where
markup reads it so, else `#ref(<label>)`, or its page with
`#ref(<label>, form: "page")`.

Nothing typed is lost without a question (#2033, SPEC §12.4). The core saves
the buffers a second after the last edit (`StudioCore.autosave`), never over
a file that changed on disk. Before the last window closes, Studio quits or
another project opens, the main process (`Studio.leave`) has each window hand
over what it still holds (`StudioWindow.flush`) and the core save its buffers
(`StudioCore.saveAll`), and asks only where a file changed on disk or could
not be written, or where no answer comes in time (five seconds for a window, ten for the core). A crash loses
what was typed since the last save, normally the last second or so.
`FOLIO_STUDIO_AUTOSAVE=off` turns the autosave off, for tests of what is not
saved yet.

Three processes:

- **Main** (`src/main/`): windows and menus, the project folder (read once,
  watched, and written when the core saves), and the app's own scheme,
  `folio-studio://app/`, which serves the renderer's page and the shared
  modules from the build. It gives each window's renderer a `MessagePort` to
  the core process.
- **Core** (`src/core/`): an Electron utility process that loads the native
  addon (`folio-node`), opens the project from the files the main process
  sends (`Project.open` over a store in memory) and keeps an `Editor` of its
  buffers. It serves each window with `@folio/client`'s `serve`: what
  `@folio/editor` asks of a core (buffers, transactions, undo and redo, the
  build's pages with the caret maps of those in view, glyphs), what `@folio/panels` asks
  (builds, completion, hover, inspection, styles, insertable elements,
  diagnostics, a deck's manifest, and the style editing of `folio-node` 0.2.11:
  rules, declarations, an element's formatting, promote and masters), saves, and a call that waits for the
  changes a window did not make itself: another window's edits, buffers
  reloaded from disk, unsaved buffers whose file changed on disk (kept, a
  conflict), files removed and that the list of files changed. Saves go to
  the main process, which writes the file; when the watcher reports it back, the editor knows its own
  write (SPEC §12.4's saving rules). Each window has `folio-node`'s
  `Typing` for the build it lays out (PDF or live, no version), settled
  after each of its layouts: a keystroke it reads answers the page the
  typing fast path set again with the transaction, and the window shows it
  at once, then asks for that page's caret stops; other windows hear of the
  edit without the page (#147).
- **Renderer** (`src/renderer/`): an `EditorSession` on the core, drawn and
  typed into by `<folio-editor>`, and `Panels` on the same session with
  their web components. `app.ts` starts the page, and `StudioWindow`
  (`window.ts`) follows the project and puts the window's parts together,
  each in a module of its own that its header lists. Save (Ctrl+S) saves every modified buffer, as the core
  does by itself a second after the last edit; undo and
  redo in the Edit menu are the session's. It runs sandboxed, without Node.
  After each full layout it asks the core for the build's misspelled
  words (`Project.spelling`) and each page's squiggles (`Pages.overlay`),
  drawn with `<folio-editor>`'s `setOverlay`; with the caret in a
  misspelled word, the spelling panel offers the dictionary's suggestions,
  and choosing one corrects the word as one undo step
  (`Project.correction`, made in the core in the same step as its check,
  through the session's queue; `src/renderer/spelling.ts`, #148). The
  squiggles come a page a call, so a keystroke waits for one page's at most.
  Chromium's `DeferRendererTasksAfterInput` is off: it held the core's
  answer to a keystroke back until the next frame, a frame more between key
  and pixels.

Security: context isolation, a sandboxed renderer without Node integration
(and the operating system's sandbox for every renderer, unless Chromium is
started with `--no-sandbox`), a strict content security policy on the page
and on every answer of the app's scheme (no inline script, no eval, no
network; inline styles only, which the shared modules' shadow roots use), every request off the app's scheme cancelled, every permission
denied, no navigation away, no new windows and no `<webview>`; links to the
web open in the system browser. The smoke test checks each in a running
window.

## Building

`npm run build` checks the types with `tsc` and writes `dist/` with
`scripts/build.mjs`, without a bundler: Studio's TypeScript (erasable syntax
only) with its types stripped, and the modules the renderer imports
(`@folio/editor`, `@folio/panels`, `@folio/viewer`, `@folio/client`,
CodeMirror and Lezer) copied into `dist/renderer/lib/` with their imports
rewritten to paths the app's scheme serves.

## Installers and updates

`npm run package` (`scripts/package.mjs`) builds the addon with
`scripts/addon`, stages the app and builds installers with electron-builder
(`electron-builder.yml`): an AppImage and a `.deb` on Linux, an NSIS
installer on Windows and a `.dmg` on a Mac, unsigned, in `release/out`.
A packaged Studio checks the repository's latest GitHub release for an
update when it starts (`src/main/update.ts`, electron-updater); nothing
is published from a build. `docs/studio-packaging.md` describes the
builds, what an unsigned installer shows its users and how a release
would publish Studio.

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
  window, waits for page 1 to be drawn exactly with ink on it and the
  source pane to show the entry, presses twenty keys on page 1, 120 ms
  apart, checks that each takes the typing fast path and reports the time
  from each key event to the paint of the page's canvas with it (p50, p95,
  max) against two frames at 60 Hz, and to the start of the next frame,
  when the frame holding the paint has been presented, waits for the full layout after the
  pause, undoes the word, saves, and changes
  the file on disk to see the watcher reload it into the buffer, the source
  pane and the page. Then it waits for squiggles under the exam's two
  words the dictionaries lack, puts the caret in one, and corrects it with
  the first suggestion. It prints a JSON report.

  ```bash
  FOLIO_NODE_ADDON=/tmp/folio.node xvfb-run -a node_modules/electron/dist/electron \
      studio/dist/main/smoke.js tests/corpus/acceptance exam [--screenshot page1.png]
  ```

  `cargo test -p folio-node --test it studio::` runs it on the acceptance
  exam with the addon the test build made, under `xvfb-run` where Linux has
  no display, and with `--no-sandbox` as root; it is skipped where Electron
  or Studio's build is missing. `scripts/check.sh` installs Electron's
  binary for it.
- The end-to-end tests (`e2e/`, #159, SPEC §14.2) drive Studio as a user
  does, through Playwright's Electron support (`playwright-core`, a
  development dependency): keys typed on the page with undo (Ctrl+Z) and
  redo (Ctrl+Shift+Z) round trips that end with the source as it was, a
  deletion and a newline undone in order, and a save from the Save button
  (`editing.test.mjs`); text composed through an input method, as the
  DevTools protocol drives one, Polish by dead keys and Chinese by pinyin
  with a candidate chosen, a cancelled composition and an undo of a
  committed one (`ime.test.mjs`); each way out of a session with text not
  saved, and the questions Studio asks (`unsaved.test.mjs`); and ARIA snapshots of the toolbar, the
  page view and the panels with the caret in a question, compared with
  `e2e/snapshots/*.yml` (`a11y.test.mjs`; `FOLIO_BLESS=1` writes them
  again). Each file starts Studio on a copy of the acceptance exam.

  ```bash
  npm run build -w @folio/studio
  FOLIO_NODE_ADDON=/tmp/folio.node xvfb-run -a npm run e2e -w @folio/studio
  ```

  `cargo test -p folio-node --test it studio_e2e::` runs them with the
  addon the test build made, so `scripts/check.sh` does on Linux; on
  Windows they run the same way, from the Windows checks. Without
  Playwright, Electron, Studio's build, the addon or a display they are
  skipped with a note. Menu accelerators are the system's, which
  synthetic keys do not reach, so a save is the Save button's.
