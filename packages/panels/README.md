# @folio/panels

The panels of Folio's editor (SPEC §12.4, #1389): an inspector, an insert
menu, a style panel, a source pane, diagnostics, a variant switcher and a
step strip, beside @folio/editor's page view and on its `EditorSession`.
Folio Studio and host applications wrap the same modules; hosts own the
layout of the panels, windows, menus and storage.

Seven layers:

- The core's end (`core.ts`). `PanelsCore` is what the panels ask:
  `builds`, `complete` and `hover` (the language server's completion and
  hover), `inspect` (the element at a place, with its schema's fields and
  the values its call writes, its classes and the elements around it),
  `styles` (its computed style with the declaration behind each property),
  `insertable` (the elements a call can make), `check` (a build's
  diagnostics) and `deckManifest`, all in bytes of the sources' UTF-8 text.
  `addonPanelsCore(project)` makes one from `folio-node`'s `Project` (API
  0.2.7), and `servePanelsCore(port, core)` serves one over a MessagePort
  to a `PanelsCoreClient`.
- The headless models (`models.ts`). `Panels` makes them on one session,
  core and build and keeps them in step: `BuildSwitcher` (the variant,
  target and version edited; choosing one changes the build object an
  `addonCore` lays out, in place, and lays out again), `DiagnosticsPanel`
  (checked again after edits, by file, `reveal` selects what one points
  at), `Inspector` (the element at the caret, a breadcrumb whose elements
  it can pin, its `form` from the core's `inspectorForm` or its fields'
  types (widgets, labels and help in the panels' `lang`, drag handles,
  a grid; `inspector.ts` turns inputs into source), fields, classes and
  hints set by `setInput`, `step` (a spinner's buttons), `setField`,
  `removeField`, `setClasses` and `setHint` as undo steps), `StylePanel` (the computed
  style of the inspector's element by group, filtered, `reveal` of a
  declaration), `InsertMenu` (the elements and the components' entries,
  from the core's `insertMenu` or `insertable` (`insert.ts`), filtered as
  typed; `insert` makes an `insertElement` operation: a block after the
  caret's block, its body indented to it, an inline element at the caret
  or around the selection, with placeholders for required fields and the
  caret in its body, on an entry's placeholder text) and `StepStrip` (a deck's slides and steps, the page
  the caret is on, `choose` to show one). Requests wait for the edits
  before them, and answers a later request overtook are dropped. They tell
  views what to show by `Panels.subscribe` (`reveal` a range of a file,
  `page` to show).
- The source pane (`./source`): CodeMirror 6 extensions on a file of the
  session. `folioSync` keeps the document and the buffer in step both ways
  (typing in the pane makes `editSource` transactions, so undo, the page
  view and the panels see them), with completion (`folioCompletion`),
  hover (`folioHover`), the file's diagnostics (`folioLint`) and
  highlighting of content and stylesheets (`folioHighlight`), undo and
  redo through the session's one history (`folioHistory`), the caret kept
  in step with the page view's (`folioCaret`), go-to-definition on F12 or
  a Ctrl/Cmd click (`folioDefinition`) and rename on F2 (`folioRename`),
  from API 0.2.14 (`Panels.goToDefinition`, `Panels.rename`, and
  `Panels.editSource` for *Edit source* from a point on the pages, which a
  host shows as a `reveal`; a schema page comes as a `schema` event);
  `folioSource` is all of them, `openSource` loads the buffer and makes the
  state. `onUserEdit` tells a host of each edit a person types in the pane, and
  the inspector's fields written as source send a `folio-source-field`
  event, so a host can count where source is still touched (#160).
- Style editing (`style.ts`, `masters.ts`, SPEC §5.4, §5.5, #152).
  `StyleCore` is what the style editors ask of a core (`folio-node`'s
  `Project` from API 0.2.11, `addonStyleCore`; `serveStyleCore` and
  `StyleCoreClient` over a port): each edit answers with a change, one
  replacement per file, which `makeChange` makes through the session as
  `editSource` steps. `StyleEditor` follows the inspector's element: the
  project's rules that style it, each declaration set by `setProperty`
  (or a new rule from its `suggestions`), and formatting the element alone
  as the project's mode allows (`format`: a tracked override in local
  mode, its id rule in strict mode; `addClass` in strict mode without an
  overrides sheet), `promote` of its override, and refusals in `error`.
  `MasterEditor` lists the page masters with their headers and footers,
  slide masters with their placeholders and layouts (`entries`), and sets
  their properties (`setProperty`, `setRuleProperty`, `addPageMaster`,
  `addSlideMaster`); a package's masters are `readOnly`.
  `./style-element` draws them as `<folio-style-editor>` and
  `<folio-master-editor>`
  (`defineStyleEditors()`).
- Step editing (`step-edit.ts`, SPEC §10.7, #154). `StepCore` is what the
  step editor asks of a core (`folio-node`'s `Project` from API 0.2.17,
  `addonStepCore`; `serveStepCore` and `StepCoreClient` over a port).
  `StepEditor` lists each slide's steps and step controls (`slides`,
  `badges(slide, step)`), previews a step through the step strip
  (`preview`), moves a control to another step or writes its steps
  (`moveTo`, `setSteps`), sets its effects as style edits (`setEffect`),
  and reads and writes the samples of the live region the inspector shows
  (`live`, `setSamples`). `./step-element` draws it as
  `<folio-step-editor>` (`defineStepEditor()`): the slide shown's steps as
  columns, badges dragged between them or moved by Alt+Left and
  Alt+Right, the chosen control's fields and a table of samples.
- Target views (`targets.ts`, SPEC §12.4, #153). `TargetCore` asks for a
  variant's DOCX outline (`folio-node`'s `Project.docxOutline` from API
  0.2.15, `addonTargetCore`). `DocxOutlineView` reads it for the panels'
  variant, again after edits once typing pauses and when the build
  switcher picks another variant, not while a host hides it (`shown`);
  it names each paragraph's Word style as Word shows it, counts the
  paragraphs of each style, and `reveal`s where a paragraph is written.
  `./targets-element` draws it as `<folio-docx-outline>`
  (`defineTargetViews()`).
- The accessible mirror (`mirror.ts`, SPEC §12.4, #158). `MirrorCore` asks
  for the mirror of a page (`folio-node`'s `Project.pageMirror` from API
  0.2.20, `addonMirrorCore`): the nodes of the document's semantic tree
  that hold what it shows, in reading order. `PageMirror` reads it for the
  page a host sets (`page`), again as the pages are laid out again and as
  the build changes. `./mirror-element` draws it as `<folio-page-mirror>`
  (`definePageMirror()`), a document of headings, paragraphs, lists,
  tables, figures and formulas for screen readers, hidden from sight with
  `visually-hidden`.
- The semantic toolbar (`toolbar.ts`, #150; SPEC §12.4, "Semantic
  editing first"). `Toolbar(panels, styleCore?)` shows what the caret's
  line is (a paragraph, a heading of a level, a list or enum item, from
  its markup), the elements the project and its components offer to
  insert (blocks, floats and notes, then the core's figure and notes,
  eight at most), and the classes the project's stylesheets give the
  inspector's element (`classesOf`, each rule's subject), with whether it
  has each. `setBlock`, `toggle`, `insert` and `toggleClass` are the
  session's, the insert menu's and the inspector's operations, one undo
  step each; never fonts or colours. `./toolbar-element` draws it as
  `<folio-toolbar>` (`defineToolbar()`), an ARIA toolbar with one tab stop
  and the arrow keys, a button that is on pressed.
- The local formatting panel (`formatting.ts`, #150; SPEC §12.4, §5.5).
  `LocalFormatting(panels, styleEditor)` is shown in local mode for an
  element written as a call, and hidden in strict mode: bold and italic
  toggles (the element's own override taken away where it has one, else
  one that turns its computed value over), colour, size and alignment,
  the element's own tracked overrides (declarations of origin `local`
  written inside its call, from the style panel's computed style), each
  removable, `clear` and `promote` into an id rule. Each edit is
  `StyleEditor.format`, one undo step. `./formatting-element` draws it as
  `<folio-local-formatting>` (`defineLocalFormatting()`), which hides
  itself where the panel is not shown.
- `PressGate` (`press.ts`): puts a redraw off while a control of its hosts
  is pressed, so that the control is still there for its click; every panel
  element has one, and hosts use it for lists of their own.
- Web components (`./element`): `<folio-build-switcher>`,
  `<folio-diagnostics>`, `<folio-inspector>`, `<folio-style-panel>`,
  `<folio-insert-menu>`, `<folio-step-strip>` (each given its model) and
  `<folio-source-pane>` (given `panels` and a `path`), themed by CSS custom
  properties (`--folio-panel-accent`, `--folio-panel-border`, the
  controls' `--folio-panel-radius`, `--folio-panel-button-padding` and
  `--folio-panel-field-padding`, and the others in `element.ts`, `--folio-source-*` for the pane), with `part`
  names. `./react`: `createPanels(React)`, a thin wrapper that takes React
  as an argument, with the toolbar as `Toolbar` and the local formatting
  panel as `LocalFormatting`.

Plain TypeScript with erasable syntax only, so Node runs it directly.
`tsc -p tsconfig.json` type-checks it; `node --test test/*.test.mjs` runs
its tests: the models on a stand-in core (`test/toy.mjs`), and in Chromium
through Playwright (skipped without it) the web components making their
edits and the source pane edited both ways with completion, and the React
wrapper under React 19. `node test/addon.mjs <folio.node> <exam
directory>` runs the panels on the real addon with the acceptance exam,
and `node test/inspector-addon.mjs <folio.node> <exam directory>` inserts
questions, an example and figures from the insert menu and edits them
through the inspector's forms (API 0.2.12), which `cargo test -p
folio-node --test it affordances::` runs.
`npm run check` in the workspace root runs the checks in `scripts/check.sh`.
