# @folio/editor

Editing on Folio's page view (SPEC §12.4, #1389, #146): the caret and the
selection on laid-out pages, the keyboard's editing commands, text input
and IME composition through Chromium's EditContext, and edits as
transactions with undo and redo on a core's buffers. Folio Studio and host
applications wrap the same modules; hosts own windows, menus, storage and
the shortcuts they bind first.

Three layers:

- The headless core. `EditorSession` keeps the caret and the selection as
  byte offsets of source files, moves them on the pages' caret map
  (`CaretMap`, the same moves as `folio::caret::CaretMap` on the JSON the
  core sends), and makes edits as transactions on an `EditorCore`: typing
  through `insertText` (one undo step per word), Enter through
  `splitBlock`, Backspace and Delete only over text the pages show as
  written, undo and redo, copy, cut and paste. The shortcuts for text
  structure (#150) are the core's operations, each an undo step that keeps
  the selection on its text: `toggleEmphasis` (Ctrl+B, Ctrl+I),
  `setBlockKind` (Ctrl+Shift with 0 for a paragraph, 1 to 6 for a heading,
  8 and 7 for a bulleted and a numbered item, by key code) and
  `indentItem` (Tab and Shift+Tab on an item's line, `inListItem`). In a
  table cell (`inCell`) Tab and Shift+Tab go to the next cell and the one
  before (`moveCell`), and elsewhere the focus moves on; after Escape, Tab
  always moves the focus on, so the keyboard is never trapped; a refusal changes nothing and is not reported. An IME composition is a
  provisional transaction in an undo group of its own: its text replaced as
  the input method changes it, written through `insertText` on commit, and
  undone on cancel. Calls to the core run one after another; moves wait for
  the layout of the text as it stands, typing does not. `EditorInput` binds
  an element's EditContext and key events to a session (typed characters
  from key events where EditContext is missing; AltGr, which Windows
  reports as Ctrl+Alt, is never a shortcut). For a host's panels (the
  inspector, the insert menu and the source pane of @folio/panels) it
  makes their transactions as undo steps of their own (`edit`), opens a
  file's buffer without moving the caret (`load`), lays out again when the
  host chose another build (`invalidate`), and resolves once the calls
  before are made without waiting for a layout (`drained`).
- `<folio-editor>` (`./element`): the pages drawn by @folio/viewer's
  `<folio-page>`, with the caret, the selection and the composition's
  underline over them; a click places the caret, a drag selects, and a
  double click selects the word (`clickWord`), a drag on from it by words.
  Hovering a block shows its block handle (`BlockHandles`, where the core
  has `blockAt`, `handles` and `dropBlock`, folio-node API 0.2.19): its
  outline with its element's name and a grip; dragging the grip shows the
  nearest place among the blocks around it where it would land, and a drop
  moves its lines in source as one undo step (`Move block`); Escape
  cancels the drag. A float (or a block inside one) also offers its
  placements while dragged, the body's top and foot, wrapped left or
  right, and an image or a drawing a resize grip at its right edge
  (`floatTargets`, `formatFloat`, `resizeObject`, API 0.2.21): a drop
  writes a layout hint, or its id rule in strict mode (`Place float`,
  `Resize`). A click on an input's box, or an Alt-click inside a live
  region, fires `folio-choose` with the element chosen (`selectableAt`,
  API 0.2.24), which a host inspects for the step editor. On a page with
  a margin column, a click in it adds an empty sidenote at the end of the
  body line beside it (`Add note`), and a sidenote's or margin figure's
  handle drags it to another line, marked by a caret where it would be
  anchored (`Move note`; `marginColumn`, `noteAnchor`, `addNote`,
  `moveNote`, API 0.2.27). `insertRow`, `deleteRow`, `insertColumn` and
  `deleteColumn` change the table row or cell at the caret (API 0.2.28),
  resolving with whether the core made the change; `mergeCells` merges the
  cells from the selection's start to its end and `splitCell` splits the
  merged cell at the caret (API 0.2.30). Hovering a cell of a grid shows a
  grip on each edge between its columns, which a drag moves (`Resize
  column`; `tableColumns`, `resizeColumn`). It is
  themed by CSS custom properties (`--folio-editor-caret-color`,
  `--folio-editor-selection`, `--folio-editor-page-gap` and the others in
  `element.ts`) and fires `folio-edit` and `folio-selection`;
  `revealPage(i)` scrolls a page into view. `setOverlay(i, overlay)` draws
  a host's marks over page `i` (an `Overlay` of @folio/viewer, as
  `folio-node`'s `Pages.overlay` answers one: misspelled words'
  squiggles, diagnostics), until that page shows another list.
- `./react`: `createFolioEditor(React)`, a thin wrapper that takes React as
  an argument.

The core's end: `EditorCore` is what the editor needs of a core (`open`,
`transact`, `undo`, `redo`, `layout`: a build's display lists with span
maps and their caret map, and `glyphs` of the pages a layout's `token`
names, so that a layout made while glyphs are fetched does not change them).
A core with `carets` leaves the caret map out of the layouts a session asks
for (`byPage`) and answers `carets` instead, the caret maps of the pages the session asks for (`CaretRequest`;
`folio-node`'s `Pages.caretPages`, API 0.2.53): those a view shows, which it
names with `showPages`, and those the caret and the selection need.
`caretMap` then holds these pages alone (`CaretMap.pages`); a host that reads
it elsewhere asks for a range of a file with `showRange` first. `addonCore(project, editor,
build)` makes one from `folio-node`'s `Project` and `Editor`, and
`serveEditorCore(port, core)` serves one over a MessagePort to an
`EditorCoreClient` on the page, as @folio/client serves projects. Given
`folio-node`'s `Typing` too (`addonCore(project, editor, build, typing)`),
a keystroke's transaction answers the page the core's typing fast path set
again (`EditEvent.page`, SPEC §12.4), which the session shows at once,
and then the page's caret stops (`typedCaret`), which it moves the caret
by; it lays the pages out in full once typing has paused for
`REFLOW_PAUSE` (300 ms, the session's `reflowPause` option), and at once
after an edit that took the full path.

`test/typing.mjs <folio.node> <exam directory>` times keystrokes in
Chromium on the real addon, from the key event to the frame that draws
them, against the two frames of the M8 exit criterion; `cargo test -p
folio-node` runs it on the unoptimised addon without the timing.

Plain TypeScript with erasable syntax only, so Node runs it directly.
`tsc -p tsconfig.json` type-checks it; `node --test test/*.test.mjs` runs
its tests: the session on the stand-in core, and in Chromium through
Playwright (skipped without it) the editor typing English, Polish by AltGr
and by a dead key, and a pinyin composition through EditContext into the
stand-in core in a Web Worker, and the React wrapper under React 19.
`npm run check` in the workspace root runs both in `scripts/check.sh`.
