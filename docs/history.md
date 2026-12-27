# History

What each milestone of Folio added, with the issues (`#…`) and the recorded
decisions (`D-…`) behind it. Read it when you need to know when, why or under
which name something was built; search it for an issue, a decision, a property
or a type name. It is a record, not a set of rules: [SPEC.md](SPEC.md) is the
design, [code-map.md](code-map.md) says what each crate holds, and where one
of them differs from an entry here, the entry is the older one.

A merged pull request gets one entry, in the section of its milestone. Pull
requests propose the wording in their description, and one that closes a
milestone or an epic adds what has been proposed since (`CLAUDE.md`, "Pull
requests").

| Milestone | Closed | Moved on or left out |
| --- | --- | --- |
| M0 "Skeleton" | 26 Nov 2026 | |
| M1 "Math, preview, diagnostics" | 30 Nov 2026 | |
| M2 "Structure and variants" | 30 Nov 2026 | Release 0.1, paused (D-75-6) |
| M3 "Page layout" | 2 Dec 2026 | Release 0.2, paused (D-75-6) |
| M4 "Slides" | 3 Dec 2026 | |
| M5 "DOCX" | 9 Dec 2026 | |
| M6 "Components and graphics" | 13 Dec 2026 | Office fixtures of graphics (#1142) and Word callout slices (#1241), to M7 |
| M7 "Animation and live" | 19 Dec 2026 | |
| E1 "Embedding" | 19 Dec 2026 | macOS work, to the milestone "Mac support" |
| S1 "Editor core" | 19 Dec 2026 | Typing is painted within two frames as D-146-1 measures it |
| S2 "Folio Studio beta" | 20 Dec 2026 | Signed builds, CI on three platforms and screen-reader checks, to M8 |
| S3 "Studio window and modular components" | 20 Dec 2026 | #1625 and #1614, to M8 |
| D1 "Advanced theme support" | 24 Dec 2026 | #1997 (PowerPoint), to M9 |
| M8 "1.0" | 27 Dec 2026 | A pre-release is installed and not published; the accessibility review (#2025) and the 1.0 release (#167) are deferred |
| M9 "Before 1.0" | in progress | |

## M0 to M4, and M6

- M0 "Skeleton", M1 "Math, preview, diagnostics" and M2 "Structure and variants": what SPEC §15 lists for them
- M3 "Page layout": floats, margin notes, the baseline grid, running marks and exam page furniture, with the layout-container interface, frozen as version 1, and the two-part flow state
- M4 "Slides": slides, steps and PDF step pages, the PPTX writer on PowerPoint templates, graphics, plots, and dynamic elements with their static fallbacks, quantities as text in PPTX (D-969-1), and the slides guide and project template
- M6 "Components and graphics": component packages and the conformance suite, the multicol component, graphic generators in the Style stage, plots, legends, block decorations, drawings as editable Office shapes, and the language server's editing features

## M5 "DOCX"

- the DOCX writer and style mapping (paragraph styles and `docDefaults` with Folio's line height as `atLeast` line spacing (#1241), sections, tables, floats, render templates and Word templates, numbering (headings, list items and template-placed numbers as Word lists with an instance at each gap, figure numbers as `SEQ` fields with resets), formulas as Office Math in Word and PowerPoint, cross-references and contents as bookmarks with `REF`, `PAGEREF` and `TOC` fields, footnotes and margin notes, hidden content, answer space and the baseline grid, and the exam package in Word: questions and parts as one numbered list, its styles by export name, the mark-scheme table as a Word table)
- the DOCX leak check (provenance of every logged run, field and picture, bookmarks and links named for hidden labels, and the file's text wherever the package holds it), the export report of DOCX and PPTX builds on the command line and font embedding in DOCX and PPTX (`[output] embed-fonts`, `folio_fonts::office_face`, `folio_ooxml::fonts`: TrueType faces whole in DOCX and PPTX (D-1885-1, D-2006-1), one for each style the file's text uses, not what `hidden` and `space` only measure nor a deck's footnotes, a deck's live samples and its master's footer included, with the finished slides read too, quantities and bold table headers among them (#1897), and CFF faces not embedded, with an `embed-fonts-cff` warning and the family listed as needed (D-1069-1; conversion #1077))
- the Office acceptance check (#116: every DOCX and PPTX output opens in Word and PowerPoint without a repair, and changing each main paragraph or character style restyles all its instances, checked in Word by `tests/office/probe-restyle.ps1` and in LibreOffice by `check.py --restyle`) and the Office fixtures of extended blocks beside margin notes (#698)

## M7 "Animation and live"

- explicit slides (`#slide` only, `presentation: deck | handout`; #1015) and slide elements, blocks a component declares slides in a deck build (`SlideDecl`, `slide: true` in `#element`; the exam's `question`, so a mark scheme's PowerPoint build is a deck of its questions from the paper's source; `presentation: auto | deck | handout`, `auto` a deck where a `#slide` stands or in PPTX and live builds; D-1314-1, #1314)
- deck sections as PowerPoint sections, PDF bookmarks and section-header slides (#1016)
- a section that holds no slides left out of PowerPoint's list (#1430)
- speaker notes (`#speaker`, #1287) and handout notes, handouts in PDF and Word (#1017, #1289)
- slide-level properties and several slide masters in one deck (#1288, #1321)
- PPTX animation (a step planner that gives each step change a native effect, a swap of a shape's copies or a split, with entrances and exits, emphasis, swaps and slide transitions, #1290–#1294, and motion paths, #128, and effects on whole DrawingML groups, never on a group's children, which PowerPoint drops, #1402)
- sampled frames of continuous animation (`animation-frames`: states sampled in the Style stage by `eval::sampled`, styled in the final state's place and kept in `Styled::frames`, drawings laid out in the union of their states' boxes, #1322; PDF frame pages `4b-f1` … after the start step's page, #1323; a PowerPoint flipbook: pictures on one slide, Appear/Disappear `duration ÷ n` apart, drawings written as shapes a split slide per frame with `advTm`, the states resolved in their shared box, `Maths::drawing_states`, and Select's leaving-out applied to them, #1324)
- plot series that read an animation's time, drawn again by their generator at each live frame (`style::generated_drawings`, #1119)
- the Office fixtures of DrawingML shapes, groups, line ends, text boxes with Office Math and block decorations behind the text, measured in Word, PowerPoint and LibreOffice (#1142: heads stay drawn as shapes, decorations move with their block but do not follow Word's own breaks; effects on whole groups played natively, #1402)
- Word's frames of a decorated block drawn from Folio's layout slice by slice, each later slice reaching up over the lines carried over from the page before, with a `from-pages` export-report entry (#1241, D-1241-1; a frame Word draws itself is #1452)
- the `folio-runtime` crate (the live runtime: a session with event delivery, exact replay, state across recompiles, the one-frame budget, start triggers and presenter controls; epic #1282)
- component states in stylesheets, repainted without layout (#130, #1299)
- the timer and inputs at runtime, with input values kept across edits (#134, #1305)
- the live target (#1300) and `folio present` with its presenter view and dynamic elements (#132, #1301, #1303)
- continuous animation and live regions in `folio present` (#133, #136, #1306, #1308, #1396), its windows kept in step (#137)
- the live leak check (#138)
- the live budgets measured (#1307, #1310)
- the acceptance lesson, the slides guide and the project template on explicit slides (#1018)
- the lesson exercising every live feature (#1309)

## E1 "Embedding"

Planned in #1376, epic #1377, and built before M8.

- `folio-node` for host applications such as Teaching Assistant (#1378, #1385)
- prebuilt `folio-node` packages for hosts built from a commit (`scripts/addon/`, `docs/addon.md`: Linux, with Windows and macOS by the same scripts on their systems; #1379)
- embedders' font settings (#1384)
- the deck manifest (#1382)
- a host source store and served packages (#1386, #1387)
- decks composed from many sources built incrementally, a page ending at a forced break kept whatever follows it, jumps to a slide by label (`folio::live::labelled_slide`, `goToLabel` on `Deck`, `PresentSession`, `@folio/client` and `@folio/present`) and decks opened again after an edit with their sessions kept (`Project.reopen`, `PresentSession.reopen`, `SessionController.reopened`; #1383)
- portable copies of a project for agents, exported as a folder or a deterministic zip that the command line builds as it is and imported with every build and the leak check run (`folio::portable`, `docs/agents.md`; #1388)
- the compiler in WebAssembly with a host clock, served from a Web Worker (`folio-wasm`, #1390)
- the shared TypeScript modules `@folio/viewer`, `@folio/client` and `@folio/present` (#1380, #1381)

## S1 "Editor core"

- `folio-edit` and its wiring into the world and `folio-node` (#141, #140)
- editability classes (#142)
- caret geometry and selection (#143)
- editors' overlays in display lists (#144)
- the round trip of 1,000 visual edits (#149)
- spell checking (`folio-spell`, #148)
- `@folio/editor` (editing on the page view with EditContext; #146)
- the typing fast path (`folio::typing::Typist`, `folio_core::layout::typing`: a keystroke inside one paragraph set again on its page from the last layout before the world takes the edit, greedy past 5 ms, the flow below it moved on its page with floats at the foot and notes kept, renumbered nodes kept in the span map; `Typing` in `folio-node` with its caret stops; shown by `@folio/editor` at once, with the full layout after a 300 ms pause, `REFLOW_PAUSE`; #147)
- `@folio/panels` (#1389 part 2: the inspector, insert menu, style panel, diagnostics, build switcher, step strip and a CodeMirror 6 source pane, each a headless model and a web component with a React wrapper, on `folio::inspect` and folio-node's `Project.complete`, `hover`, `inspect`, `styles` and `insertable`) and Folio Studio's shell (`studio/`: Electron main, a core utility process on `folio-node`, a sandboxed renderer editing in place with `<folio-editor>` and the panels, keystrokes on the typing fast path with Chromium's `DeferRendererTasksAfterInput` off, hosts' overlays on the editor's pages (`setOverlay`) painted in the editor's own frame (`<folio-page>`'s `paintNow`), spell checking with squiggles, suggestions at the caret and corrections made in the core in one step; Linux; #145, #140, #148)

## S2 "Folio Studio beta"

- style editing (`folio::style_edit`: rule declarations set in place and new rules in the canonical layout, one element formatted by its file's mode, a tracked override in local mode and an id rule in the overrides sheet in strict mode, promotion checked as `folio promote`'s, page and slide masters; `@folio/panels`' `StyleEditor`, `MasterEditor`, `<folio-style-editor>` and `<folio-master-editor>`, shown in Studio beside the style panel; #152)
- inspector forms and the insert menu (`folio::affordance`, `Project.inspectorForm`, `Project.insertMenu`, `@folio/panels`' `inspector.ts` and `insert.ts`; the exam's marks spinner and ready-made questions; #151), with step controls, pauses, speaker notes, deck sections, live regions, countdowns and inputs inserted where they evaluate (`MenuEntry::wraps`, `ElementSchema::bind_positional`, `@folio/panels`' `blockEnd`; #160)
- the source pane on the session's one history and caret, with go-to-definition, rename and *Edit source* from the pages (`folio_node::source_pane`: `Project.definition`, `rename`, `sourceAt`; `folioHistory`, `folioCaret`, `folioDefinition`, `folioRename`, `Panels.editSource`; #157)
- page-view editing (shortcuts for text, emphasis and lists as the core's operations, `folio_edit::Transaction::toggle_emphasis`, `set_block_kind`, `indent_item`, with Ctrl+B/I, Ctrl+Shift+digit and Tab in `@folio/editor` and Studio's Format menu; block drag on the page by its handles, `Transaction::move_blocks`, `folio::drag::drop_place`, `Project.dropBlock`, `@folio/editor`'s `BlockHandles`; floats dragged to their placements, top, foot or wrapped left or right, `folio::float_drag`, `style_edit::format_element_hint`, hints on the call and the id rule in strict mode; images and drawings resized by a grip as a share of their box, `Project.formatFloat`, `resizeObject`; table rows and columns inserted and deleted from Format › Table, `folio_edit`'s `insert_row`, `delete_row`, `insert_column` and `delete_column`, `column-tracks` kept in step; cells merged and split, `merge_cells`, `split_cell`, and column edges dragged on the page into `column-tracks` shares, `folio::table_columns`, `Project.tableColumns`, `resizeColumn`; margin notes added by a click in the margin column and moved by their handles, anchored after the last word of a body line in the same conditions, `folio::margin_note`, `Project.addNote`, `moveNote`, `noteAnchor`, `Pages.marginColumn`; inputs and live regions chosen from the page view for the step editor, `folio::choose`, `Project.selectableAt`, `<folio-editor>`'s `folio-choose`, `Inspector.inspectElement`; a semantic toolbar floating at the selection on the page (D-1569-1, #1569): the actions that fit what is selected (strong, emphasis and links for text; block kinds, list indents, references, formulas and the insert menu for the caret; *Edit*, width and alt text for objects; a question's or part's marks by their spinner) and the stylesheets' classes, `@folio/panels`' `Toolbar` and `<folio-toolbar>`, placed by Studio's `float-toolbar.ts`, reached by *Alt+F10*; and the local formatting panel, `LocalFormatting` and `<folio-local-formatting>`: bold, italic, colour, size and alignment of the element at the caret as tracked overrides in local mode, its own overrides listed, removable and promoted, hidden in strict mode; #150, #154)
- structural maths editing (`folio_edit::math`: slots, caret stops and operations that write native math, `CaretMap::math_caret`, `Editor.mathEdit`, and the headless `@folio/math-editor` with a source toggle; in Studio, formulas opened by a double click on the pages and edited there by keys, the caret an overlay layer; a new formula put at the page's caret by *Format › Formula*, a LaTeX formula's source and any formula's on F2 in a docked source field, and the formula and its caret spoken to screen readers, `folio::mirror::formula_speech`, `Project.formulaSpeech`, `describeCaret`; #155)
- graphics editing (`folio_edit::graphic`, `folio::graphic`: a drawing's parts with the rules that style them, point drags and moves as coordinates, label drags as `label-position` overrides, snapped to components' grids; `@folio/graphic-editor`; in Studio, drawings opened by a double click on the pages and edited there, their marks an overlay layer beside spelling's; drawings on a version's pages, `graphic_versioned`, `Project.graphic`'s `version`, and a strict-mode label drag one linked undo step, `GraphicCore.change`; #156)
- new drawings drawn from a toolbar (`Transaction::graphic_add`, `graphic_delete`, `folio_edit::graphic::repeats`) and quantities from the insert menu (`Transaction::insert_call`; #160)
- the variant switcher and target views (`folio::docx_outline`, `Project.docxOutline`, `DocxOutlineView` and `<folio-docx-outline>`; in Studio, a view switcher of pages, slides and the Word outline, and another variant beside the first, editable; hidden content ghosted in the page view, `Build::ghosts`, `folio::ghosts`, `Project.ghostPages`, Studio's *Show hidden*, D-153-1; #153)
- labels and cross-references (`folio_edit::Transaction::set_label`, `folio::labels`: a build's labels with their numbers, where each is written and how often it is named, and those only other builds show; `Project.labels`; Studio's *Insert > Label for This Element…*, renaming through `Panels.rename`, and *Insert > Cross-Reference…*; #160)
- document properties (Studio's *File > Document Properties…*, the `#doc` call's title and subject written as fields) and components' aggregates offered by completion and the insert menu (`#exam.total-marks()`; #160)
- tables inserted from Studio's *Insert > Table…*, text typed into empty table cells and over a placeholder that starts a line, and the acceptance exam's constructs written in Studio from a new project with no source touched (`studio/e2e/exam-by-ui.test.mjs`; #160)
- the step editor (`folio::step_edit`: a deck's steps and step controls, controls moved to another step or their steps written, effects as style edits and live regions' samples read and written; `Project.deckSteps`, `moveStep`, `setSteps`, `liveSamples`, `setSamples`; `StepEditor` and `<folio-step-editor>` in `@folio/panels`, in Studio's panels for a deck, the step strip matching a PDF editor's pages, a slide each at its last step, to the deck manifest's; #154)
- the accessible mirror of a page (`folio::mirror`: the nodes of the semantic tree that hold what a page shows, in reading order, furniture last; `Project.pageMirror` and `Project.outputPath`; `PageMirror` and `<folio-page-mirror>` in `@folio/panels`; its nodes with the places their elements are written, `MirrorNode::place`, and the caret's node said in a polite live region, `PageMirror::announcements`; #164)
- the Definitions panel (`folio::definitions`: top-level `#let` values and functions with their values and uses, set, added and removed as changes read back before they are answered; `Project.definitions`, `definitionEdit`; `DefinitionsPanel` and `<folio-definitions>` in `@folio/panels`, in Studio beside the inspector; #160)
- function fields in the inspector (`FormWidget::Function`: a closure's parameters and body, a content body edited on the page; #160)
- comments on documents (SPEC §12.5, D-173-1: remarks in the sources, `/*? … */`, passages `/*{…}? … */` and named passages `/*{…}<name>*/` with `/*? @name … */` threads, replies as `>` lines, in markup and formulas; `folio_syntax::remark`, `folio::comments`: listed and changed by text edits that change nothing but comments; written as Word comments with their markup, around inline and display formulas too, by `folio build --comments`, only where the variant shows what a remark is on and where it stands; `Project.comments`, `commentEdits` and `exportComments` in `folio-node`; `@folio/panels`' `CommentsPanel`, in Studio beside the other panels, each comment highlighted on the pages through `Pages.find`; #173)
- Studio's command palette, export of every build and compiler-pin notice (#158)
- Studio's installers with electron-builder (`studio/electron-builder.yml`, `studio/scripts/package.mjs`: Linux AppImage and `.deb` built from `scripts/addon`'s package, Windows NSIS and macOS configured, unsigned) and updates through electron-updater from the latest GitHub release, configured and nothing published, installed only when their release signature verifies with the compiler's release keys (`studio/src/main/update-verify.ts`, `docs/studio-packaging.md`; #158, #1541)
- Studio's presentation mode (*View › Present*: a presenter and an audience window on one `PresentSession` in the core process, the deck opened again after edits; `studio/src/core/present.ts`, `studio/src/main/present.ts`; #154)
- Studio's end-to-end tests (`studio/e2e`, #159)
- Studio's log of every touch of source (pane edits, *Edit source* jumps and source-only inspector fields, counted in the toolbar; `@folio/panels`' `onUserEdit` and `folio-source-field`; #160)
- *New project…* from `folio new`'s templates (folio-node's `templates()`), project settings as a form (`folio::manifest_edit` on `toml_edit`, comments and layout kept; `Project.settings`, `editSettings`; Studio's *Project Settings…*) and images and data files brought into a project (`addFile`, under `assets/`), an image inserted as a figure with its description and caption (#160)

## S3 "Studio window and modular components"

- first-party components opt-in (`[components]` with `exam = {}`, `plot = {}` …; an undeclared one's names unbound, a `component-undeclared` error naming the component and the line to add, with a fix that the language server offers as a quick fix; `disable` an error; `folio components --json` version 2 with `declared`; D-1557-1, #1557)
- the core naming no component (#1558: an Office column mapping a container declares, `ContainerDecl::with_office_columns`, `OfficeColumns`, which the Word and PowerPoint writers read instead of any component's names; the first-party sheets precompiled in `folio`'s `first_party_sheets.rs`, handed to the core by `WorldBuilder::first_party`, `register_precompiled`)
- `display: answer-space` renamed `space`, with `space-height`, `space-scale` and `space-breakable`, and no aliases for the old names (D-1559-1, D-1585-2; #1559, #1585)
- shuffled versions described as a general build axis (D-1585-1)
- the unit registry (#1560: quantities read in the project's registry, the `units` component's since #1584, the SI set and the units, prefixes and named constants components and packages declare, `UnitDecl`, `PrefixDecl`, `ConstantDecl`, `[units.<symbol>]`, `[prefixes.<symbol>]` and `[constants.<name>]` in a package's manifest, a clash an error `unit-registry`, D-1560-1; named constants as quantities through `constant(name, show:, digits:)`, D-1560-2)
- the physics component (`folio-component-physics`, SPEC §13.6, #1561: CODATA 2018 constants with English and Polish words and units beyond SI, `ly`, `pc`, `AU`, `atm`, `bar`, `kWh`, through the units extension point; no elements yet; `tests/corpus/physics`, `docs/guide/physics.md`)
- citations as the first-party component `citations` (`folio-component-citations`: `#cite`, `#bibliography`, `citation-style`, importers `bib` and `csl-json`, `bib(path)` now `read(path, format: "bib")`) on the reference-text extension point (`ReferenceDecl`, `Component::references`, field type `files`; `resolve/reference.rs`, `Resolution::reference_text` and `reference_list`; D-1586-1, #1586)
- the `units` component (`folio-component-units`, SPEC §13.8, #1584): `qty`, `unit` and `constant`, the unit registry and unit speech moved out of the core onto the maths extension point
- `num` and the decimal marker stay in the core
- the core reaches quantities only by the unqualified maths function names `qty` and `unit` through the host, with plain text and a `no-units` warning where no component declares them (D-1584-1)
- components read each other's declarations through `ComponentsCx` (`Component::math_in`, `check_components`)
- a call's plain text (`MathOutput::plain`, `TextPiece`) makes a lone call text in Word and PowerPoint
- projects that write quantities declare `units = {}`
- spelling as an opt-in module (`folio_spell::Checker::load`, `loadDictionary` and `dictionaries` in `folio-node` and `folio-wasm`: no crate carries dictionaries, which live in `dictionaries/`, ship in the `@folio/node` package and are loaded by Studio's core at start; the `spell` Cargo feature of #1565 removed; D-1587-1, #1587)
- maths functions, a component extension point for formulas (`MathFunctionDecl`, `Component::math`, `MathNode`s mirroring the math tree with `MathNode::Arg` for maths arguments, speech pieces in English and Polish; `Node::Call` and `Node::CallArg` in `folio-math`, set, read, spoken and written to Office Math as their bodies, a call kept whole on its line; resolved after script bindings and the core's names of math, qualified or by the one component that declares it; the conformance suite's `Check::Maths`; SPEC §8.4, D-1583-1, D-1583-2; #1583)
- quantities edited as the `units` component's maths function (`Structure::Quantity` written from the declaration of `qty` and refused where no component declares it; `Editor.mathFormula`'s `param`, each argument of a component's maths function named by its parameter, spoken by `@folio/math-editor`, "the unit of the quantity"; #1584)
- project templates from components (`ProjectTemplateDecl`, `Declarations::project_templates`, checked by the registry; the exam package's `exam`, the core's `notes` and `slides`; `folio::templates::templates(&Registry)`, `folio new` and folio-node's `templates()` with `component`; D-1564-1, #1564, and from first-party components carried as packages: `[templates.<name>]` of a bundled package, read from the files the compiler carries, its `folio.toml` declaring `exam = {}`; `folio::templates::templates_with`, `bundled_templates`; none while a native component of the name stands for it; D-1588-3, #1588)
- packages given the exam's extension points (#1562): aggregates (`[aggregates.<name>]`, D-1562-1)
- editor affordances and insert-menu entries (`[affordances.<element>]`, `[insert.<name>]` with the call as markup; `folio_core::project::package_editor`, `folio_core::package::insert`; D-1562-2)
- project templates (`[templates.<name>]`, a folder of the package whose `folio.toml` declares it by `path = "{package}"`; `folio::templates::package_templates`, `Template::files_at`, `folio new --package`, folio-node's `templates(packageDir)` and `templateFiles`; D-1562-3)
- computed fields (`[computed.<element>.<field>]`; `folio_core::package::computed`; D-1562-4) and page furniture (`[furniture.<name>]`, called per page with number, left, last, lang and marks; `folio_core::package::furniture`; D-1562-5) and Office mappings (`[mappings.<element>]` with `targets`, `fallback` and a `function` whose plain-data blocks are the `export` call's on Word and PowerPoint; `folio_core::package::export`; D-1562-6), each a function of the entry file where it computes, first-party components carried as packages compiled into the compiler (`folio::bundled`, files under `@<name>` in every world and read-only, used where the project declares the name and no native component has it; D-1588-1, #1588), their sources parsed once per process, only when a build reads them (`Source::deferred`), and the names of their elements carried beside them for the error at an undeclared use (`BundledPackage::elements`; D-1623-1, #1623)
- the exam written as a bundled package (`crates/folio/packages/exam`, `folio::bundled::EXAM`, its outputs compared byte for byte with its former crate's by `exam_package.rs`), with package lints over several elements, hints and related places, an instance's `index`, and positional fields in `#element` (D-1588-2, #1588), and its Word and PowerPoint mappings declared in its manifest, with `office.fol`'s `office` giving each block's body on PowerPoint (D-1562-6)
- the exam a first-party package the compiler carries (`crates/folio/packages/exam`, D-1588-1), its crate `folio-component-exam` removed, a bundled package's files the compiler's and not the project's, left out of `World::source_paths`, `file_paths` and a build's files and given no node ids (D-1588-4; #1588)
- a first-party package a project does not declare read only for its names, which `component-undeclared` gives (`folio_core::package::undeclared_bundled`; #1624)
- Studio contributions from components (`folio_component::StudioContributions`: status items, summary panels, commands and variant roles as plain data, checked by the registry, and a package's `[studio]` tables; `folio::contributions`, `Project.contributions`, `@folio/panels`' `ContributionsModel`, `<folio-status-item>` and `<folio-summary-panel>`; placed by Studio through its frame, the exam's marks, *Questions* panel and *Paper* / *Mark scheme* roles among them; D-1563-1, #1563)
- Studio's window frame (`studio/src/renderer/frame.ts`: a title bar, a navigator, a context panel and a dock as WAI-ARIA tab lists and landmarks, collapsible and resized by splitters, their layout kept per project, with `addTab`, `setAvailable`, `setBadge` and `addStatus` for contributions; Inter and Source Serif 4 bundled under the OFL; `@folio/panels`' padding, radius and step-strip direction hooks; D-1567-1; #1567)
- the navigator's Outline and Files tabs (`folio::outline`, `Project.outline`: sections, slides and components' questions and parts with their numbers, following the caret, going to an entry, reordered by drag or Alt+Up/Down through `drop_place`; Files making, importing, renaming and deleting through the store, made on disk first and never over a file; `move_blocks` moving a call with the label after it; #1568)
- Studio's export dialog (#1571: every build but the live one as a checklist of variants' targets and versions kept per project, each file's path and last state, exported one at a time in the core with progress and Stop, then the leak check's answer and each Word and PowerPoint file's export report, the last leak check in the status bar; `Project.checksLeaks`) and *Present* from the slide and step at the page caret, first-party components declared from Studio's New Project dialog (`folio::templates::declare`, `Template::files_declaring`; folio-node's `components()` and `templateFiles(.., components)`; D-1602-1)
- Studio's compare and view modes (#1570: compared panes headed by their variant in its role's or its place's colour and the page in view, scrolled together or apart, the caret beside followed by the first pane; the Slides view's slide sorter and step cards, the slide in view where *Present* starts; the Word outline in the centre; `studio/src/renderer/views.ts`; D-1570-1)

## D1 "Advanced theme support"

Epic #1648: what a school's own theme needs without workarounds. The theme
itself lives in packages and example projects, never in the core.

- rounded corners (`border-radius` on blocks, headers, cells and images, in PDF, Word and PowerPoint; #1630)
- inline boxes with backgrounds, borders, padding and radius (pills and highlights; #1631)
- blocks as wide as their content (`width: fit-content`; #1632)
- images cropped to a box and clipped to rounded corners (`object-fit`; #1633)
- content aligned in a box of fixed height (`align-content`; #1634)
- `rem` lengths (#1635)
- tokens set on an element for everything inside it (D-1636-1, #1636)
- page and slide-master backdrops, a generic layer drawn on the page with named regions (D-1637-1, #1637)
- slide fields read by a master's furniture (D-1638-1, #1638)
- slide grids as placed shapes (`pptx-grid`; #1639)
- slide areas beyond title and body (`slide-area`, a layout's named areas; #1640)
- elements that packages animate (`[dynamic.<element>]` with `init`, `on`, `draw` and timed `next:`, Folio keeping state and clock; the timer an example package, `#countdown` and `folio-component-timer` removed; D-1641-1, D-1713-1, #1641, #1713)
- state selectors on any part of a selector, paint only, with `static-state` for targets that cannot play them (#1712)
- SVG icons in the colour of their text (D-1642-1, #1642)
- run-in headings (`display: run-in`, a linked separator style in Word; D-1643-1, D-1643-2, #1643)
- template primitives labelled with the element's number (#1644)
- packages' output files (`[outputs.<name>]`, the regions of scanned papers as an example; D-1645-1, #1645)
- `align-box: body` (D-1646-1, #1646)
- compound units with a solidus (#1647)
- page furniture with start, centre and end items and `page-count()` (D-1331-1, #1330, #1331)
- hanging list markers (`marker-position: hanging`; #1332)
- graph paper with `grid-levels` and answer space over a `background-grid` (D-1337-1, D-1337-2, #1337)
- `label-avoid` (#1230)
- answers printed over their ruled space (`display: overlay`; D-1327-1, #1327, with column sets, tables and widened blocks over it, #1679)
- lists of an element's instances (D-1328-1, #1328)
- totals and marks hung in the margin (#1343)
- packages that use another component's elements (`uses = ["exam"]`; D-1338-1, #1338)
- layout roles by `placement` (D-966-1, #966) and figures in place by default (D-883-1, #883)
- the Word and PowerPoint mappings of all of these, approved by the user plan by plan in the Office plan and checked in real Word and PowerPoint: in Word, frames, borders, fills, rounded blocks across pages, list indents, answer space, run-in numbering, table cells, columns and notes on every page master
- in PowerPoint, text on layout's baselines, slide titles at the PDF's height with their look and line spacing in the slide master and layouts (D-1969-1, D-1996-1, #1969, #1996, #2014)
- line spacing as a percentage (D-1960-1, #1960)
- table cells' margins from layout (D-1986-1, #1986)
- quoted text in scripts as upright letters (D-1982-1, #1982)
- shrinking by PowerPoint's whole sizes (#2007, #2010)

## M8 "1.0"

### Language, styles and layout

- variants' switches (`[switches]` in `folio.toml`, tested by `@variant[audience=teacher]`, `#in-variant(audience: "teacher")` and `switch.audience`, `folio_core`'s `variants::condition`, in completion, hover, the inspector and Studio's *Project Settings…*; D-1329-1 to D-1329-3, #1329)
- content collected at a named point (`collect: "name"`, `#collected("name")`, an entry for each question or part under its full number or in a layout of its own with `#full-number()` and `#slot()`; moved by Select's last step, `variants::collect`, and counted where it is written; D-1335-1, #1335)
- display modes on the nodes of render templates (`Expansion::withheld`; D-880-1, #880)
- `:not(<compound>)` in selectors (D-1342-1, #1342)
- `space-scale` scaling all writing space and `space-allowance` the content's height alone (D-1336-1, #1336)
- horizontal space (`#h(18pt)`, in Word and PowerPoint one space widened by character spacing; D-1345-1 to D-1345-4, #1345)
- inline formulas in display style (`math-display`, `\displaystyle`; D-1333-1 to D-1333-3, #1333)
- alignment points (`align-point`, `center` and `baseline`: margin notes and pictures stand by a point of their own, `flow::AlignPoint`, `layout::math::Places`; D-965-1 to D-965-3, #965; a drawing's own centre and baseline shown on open drawings in Studio, dragged or set by the tools M and B, `graphic_set_center`, `graphic_set_baseline`; D-965-5)
- text wrap beside a figure's own paragraph (`wrap-align`; D-1778-1, #1778)
- short column sets as one column and columns made level on a baseline grid (`column-min-lines`, `LayoutCx::stretches`; D-1344-1, D-1344-2, #1344)
- blocks kept on one spread (`keep-on-spread`, the warning `crosses-spread`, `layout::page::spread`; D-1340-1, #1340)
- a placeholder for an image whose file is missing (`image > placeholder`, `missing-image`, an error with `--ci` and in strict mode; D-1341-1 to D-1341-3, #1341)
- anchors of notes and floats that take no part in line breaking (`Segment::anchor`; D-1833-1, #1833)
- quotation marks that close after a formula or an image, also where content is read as plain text (`folio_text::QuoteReader`, `style::languages`; D-1853-1, D-1858-1)
- PDF/UA-2 on PDF 2.0 with formulas as MathML as an opt-in (`[output] pdf-standard = "ua-2"`, `folio_math::mathml`, checked by `tests/pdf/corpus.py --ua2`; D-162-1 to D-162-3, #162)
- declared margin notes edited on the page (`folio::scope`, `Pages.marginNotes`; D-1614-1, #1614)
- node ids made when a host first asks for one (#358)
- a broken file parsed again only around the edit (#390)
- cheaper package lints and totals (#1625)
- an editor's caret maps made and sent page by page (`folio::caret::CaretPages`, `Pages.caretPages`, `EditorCore.carets`; D-1906-1, #1906)
- copies, formulas and shared text counted against the memory limit (#677, #374)
- long strings hashed and read once (D-1802-1, D-1838-1) and a limit of 16 MiB on the entries of outlines, lists and collections (D-1803-1)
- a line that closes a template's grid, such as a question's total, kept with the grid's last line (`Item::closed`, `Tear`; D-1939-1, #1939)
- short parts beside a slash, such as `m/s`, kept on one line (D-1954-1, #1954)
- a space typed at an end of a formula's quoted text in place of the one Folio sets there (`office_row`; D-2023-1, #2023)
- hidden elements measured with their render templates and trailers (D-1953-1, #1953)
- margin notes that move on to a page of another master set in the column they land in (`Note::body`; D-1963-1, #1963)
- a deck's first slide starting where the others do (`PageRequest::drops_start`; D-1957-1, #1957), each area of a slide starting and ending as a page does (`Run::band_pages`; D-1977-1, #1977)
- layout containers in a slide's areas on the slide's baseline grid (`Run::snap_area`, `lay_alone`; D-1980-1, #1980)
- slides set by areas tagged as the same slides without them (D-1987-1, #1987)
- displays in a row as far apart as paragraphs (`space-before: auto`, `layout::InRow`; D-1981-1, #1981)
- displays, drawings, tables and code of a footnote in the size of the note's text (D-1994-1, #1994), the rest of a footnote that continues on a page of another master broken again from the character where the page before ended (`State::start`, `Run::rest`; D-1967-1, #1967)
- tables in notes as wide as the page or margin column that sets them, and reported overfull there (`NoteWidths`, `Reports`; D-1988-1, #1988)
- the mark of a continued footnote before the table or display its page goes on in, outside its box and tag (`Run::mark_before`, `Tagger::mark`; D-2001-1, #2001)
- in a column set that keeps its notes under its columns the last line moved on to the next column, or the next page, with a note that does not fit whole below it (D-2003-1, #2003, D-2012-1, #2012), and the rest of a note that finds no room under its column set under the next column, or the first of the next page (`layout::page::container::Place`; D-2017-1, #2017)
- tables as wide as the region they are set in, a column or a block that takes in the margin column (`Band::others`, `flow::Setting`; D-1955-1, #1955, D-851-1, #851)
- a cancelled query's waiters released as cancelled by a patched `salsa` (D-486-1, #486)
- the security review (`docs/security-review.md`, #166: limits on untrusted PDF and SVG figures, SPEC §14.3, Office templates that reach outside the document refused, `folio_ooxml`'s `outside`, D-1825-1, the leak check reading every page of a PDF or failing with `leak-unsearched`, D-1841-1, `scripts/third-party-advisories.sh`)
- Studio's tests and unsigned installers in CI on Windows and macOS (`studio.yml`, `studio-installers.yml`; #159)
- Studio saving by itself a second after the last edit and before every way out, asking only where something would be lost (`StudioCore.saveAll`, `Studio.leave`; D-2033-1, #2033)
- pictures whose `width` is a part of their lines sized in the lines they are set in, on any page master, in cells, columns, floats and slides (`LineFit`, `Fragment::line`; D-1866-1, D-1866-2, #1866)
- in Studio clicks and text being typed kept through a redraw (`PressGate`, `redrawFields`, `restoreTyped` in `@folio/panels`; D-1880-1, #1880)
- the keyboard kept on the page in Studio after an undo in a formula, after Escape or a click outside it and after every action of the floating toolbar, with an edit that is not made said in the status bar (`EditorSession.onRefused`, `REFUSALS`; D-2042-1, #2042, #2043)
- spaces typed at the end of a cell, a list item, a heading or a paragraph kept (`Transaction::insert_text`, `typed_text`) with the caret drawn after them, and Tab and Shift+Tab between a table's cells (`CaretMap`'s `places`, `EditorSession.moveCell`; #2040)
- Enter in a table's pipe row going to the cell below, with pasted lines on one line (`EditError::InPipeRow`, `CaretMap.under`), letters typed beside bold or italic text going inside it (`inside_emphasis`), and copy, cut and paste on Studio's page (D-2066-1, #2066, #2067)
- a caret stop in the box of an element's empty body, such as a mark scheme's empty answer, and none in the space of content a variant leaves out, where a click takes the caret away (`folio::caret::Bodies`, `CaretMap::with_bodies`; D-2041-1, #2041)
- slides longer than their page presented page by page (`LiveSlide::places`, `Position::part`, `Session::go_to_part`, `Standing`; D-2044-1, #2044)
- the editor's caret map looking each source node up once (`span_map::NodeMap`, #1906)

### Word and PowerPoint

- in Word and PowerPoint: the ruled lines of answer space on slides as shapes behind the text, from Folio's layout (`folio::pptx::ruled`, `layout::ruled_lines`; D-1875-1, #1875)
- drawings' labels by their baseline on exact lines, with room in Word for what it sets and fractions on slides clear of what they label (`shapes::Label::room`; D-1900-1, #1900, D-1912-1, #1912)
- pictures' PNG fallbacks with a palette where they have at most 256 colours and made on other threads (D-1907-1, D-1907-2, #1907)
- short column sets set as one column as in PDF (`Fragment::one_column`; D-1344-3)
- inline formulas in display style at a display's size (`omml::Enlarge`; D-1333-3)
- a missing image's box as an editable text box with its `alt` text, or a picture of it in Word's text boxes and footnotes (`folio::missing`, `layout::BoxText`; D-1341-4)
- in Word pictures lowered or raised in their line by `w:position`, centred by their own centre with a one-sided indent, and margin boxes set off from their line where their paragraph began on an earlier page (D-965-4)
- short formulas kept whole in table cells by taking room from the cell's margins (D-1883-1, #1883) and words too, with no hyphenation in cells whose words Folio sets whole (D-1894-1, #1894)
- a formula alone on its line kept inline by a zero-width space beside it (D-1892-1, #1892)
- boxes around ruled answer lines as shapes behind them, with ruled lines kept apart (`docx::framing`; D-1893-1, #1893)
- boxes at a grid cell's edge without the spaces the cell drops (#1891)
- exam parts hung in the page's number column, with answer lines and templates' rules inset by what Word draws past them (D-1924-1, #1924)
- a table's own outer lines and header rule kept over its cells' lines where the two meet (D-1926-1, #1926)
- the line above footnotes where the PDF has it (`NoteSeparator`; D-1925-1, #1925)
- the line that closes a template's grid, such as a question's total, taken into the grid's last cell so that it keeps with the lines before it (`docx::tables::take_closing`; D-1923-1, #1923)
- margin boxes level with their line as Word sets both (`docx/notes.rs` `level`, `TextLine::word_baseline`; D-1819-1, #1819)
- in PowerPoint words kept whole in narrow table columns by taking room from the cells' margins (D-1890-1) and header rows no bolder than the stylesheet makes them (D-1890-2, #1890)
- the placeholders of a declared layout's text areas as large as the areas and PowerPoint's insets, so that text starts where the PDF's does (D-1903-1, #1903)
- in Word columns before a page of another master balanced by an empty continuous section (D-1956-1, #1956) and margin notes placed by the lines and the margin column of the page they are on, on any page master (D-1946-1, #1946)
- formulas that nothing stands above, first in a cell, at a page's top, below a table or in a footnote, as high as the PDF's by their own spacing and line (`first_formulas`, `note_formulas`, `omml::lift`; D-1993-1, #1993)

### Themes carried by packages, and later fixes

- for themes carried by packages (#2045–#2061): fonts of packages (`fonts/` beside `folio-package.toml`, `folio_core::fonts::package_fonts`, `Pin::Package`, `font-clash`; D-2045-1, #2045), their stylesheets as files of the cascade, with errors shown in them, `style` as a list, `optional-styles` that a project or variant lists as `@school/theme/access.fsty`, and slide masters, layouts, page masters and `@export theme` from packages, replaced by the project's of the same name (`package::listed_styles`, `ComponentHost::sheet_component`; D-2046-1, D-2047-1, D-2048-1, #2046, #2047, #2048)
- italic and bold text set in a face that is neither reported (`font-look`) and the missing faces of a locked family added by `folio fonts lock` (`folio::faces_to_lock`; D-2055-1, #2055)
- the cells of a table's header rows and rows in selectors (`cell:header`, `cell:nth-row(n)`, `style::cell_places`; D-2049-1, #2049)
- an element's number or bullet styled by itself (the part `marker`, `StyledNode::marker_style`; in Word its list levels and figure fields, in PowerPoint its bullets, with the room of a larger marker in the paragraph's spaces, `TextLine::marker_room`, `without_marker`; D-2050-1, #2050)
- headers and footers widened over the margin column (`extend`, `PageMaster::furniture_region`; in Word a negative indent with tab stops of its own, `HeaderStops`; D-2051-1, D-2051-2, #2051)
- lines a set distance apart, closer than the font's height too (`line-height`, `layout::paragraph::LineStrut`; in Word exact lines, at least so beside formulas, pictures and larger or shifted text, in PowerPoint a percentage; D-2052-1, D-2052-2, #2052)
- named fields on `#doc` printed by furniture and templates (`field(doc.kind)`, `layout::doc_fields`; D-2053-1, #2053)
- trailers on a line of their own below an element's content, kept with its last line (`trailer-position: below`, `docx::tables::keep_trailer`; D-2054-1, #2054)
- steps restyling the parts of elements (`StepStyle::parts`), formulas in the weight of their text (`math-weight`, `Fonts::math_faces`; in Word and PowerPoint Office's bold maths, `omml::Math::bold`, a step that turns a formula bold a slide of its own; D-2056-1, #2056)
- the first lines of a table row on one baseline and lines of a formula alone as tall as text (`layout::flow::share_baselines`, in Word by where it sets them, `docx::tables::first_line`; D-2057-1, #2057)
- graphic primitives in headers, footers and pieces (`DRAWING_FURNITURE`, `layout::drawn_furniture`; pictures in the line in Word, shapes in PowerPoint; D-2058-1, D-2058-2, #2058)
- slide areas that share a top placed as one row (`align-areas`, `SlideLayout::row`; D-2059-1, #2059)
- a section in a slide area written once (#2060) and the boxes of render templates in headers, bodies and grid cells, and the pieces of a slide's header and footer, as shapes behind their text in PowerPoint (`pptx::boxed`, `PieceBox`; D-2061-1, D-2061-2, #2061)
- text below a shape on a slide kept below it however little room is left (`body_at_text`; D-2082-1, #2082)
- markup beside an edit kept what it is (`folio_edit`'s `mend`, `Transaction::replace_text`; D-2083-1, #2083)
- selections on the page deleted, cut, typed and pasted over across bold, italic and linked text, markup emptied going with its text (`Transaction::replace_selection`, `Shown`; D-2098-1, #2098)
- a cost for page breaks inside a block (`break-cost`, `Boundary::soft`, added up over nested blocks and below the keeps; set by the exam package for questions and parts; D-2102-1, #2102)
- page ends chosen by looking at the three pages after a page in PDF builds (`page-breaks: look-ahead | forward`, `layout::page::lookahead`, windows kept in the page cache, the caret's line held by `<folio-editor>` when the full layout comes in; D-2103-1, #2103)
- lines divided inside a ligature measured as they are drawn, the letters beside the break shaped again in one place (`layout::cut`, `Shaped::shape_part`, `Breakable::short`; D-2114-1, #2114)
- a Windows pre-release prepared and not published (version `0.1.0-alpha.7`, shown with its commit by `folio --version` and Studio's *About*, set by `scripts/release/set-version.sh`; a pin of a pre-release a `compiler-pin` warning with a fix that moves it, `folio::pin`, D-2029-1; `scripts/release/build-windows.ps1`, run by `studio-installers.yml`; guide pages on Studio and on reporting a problem; #2029)

## M9 "Before 1.0"

- the Office modes (`[output] office = "editable" | "match-pdf"`, `--office`, Studio's export dialog; `editable` the default, Word and PowerPoint files in Office's ordinary formatting, written by walks of their own in `docx/plain.rs` and `pptx/plain.rs`; D-2031-1, #2031)
- one project of several documents (`--entry <file>` on the commands that build, `Manifest::parse_for`, `World::set_entry`, the output placeholder `{dir}` in the default path, portable copies of one document with `left_out`, `Project.setEntry` in `folio-node`; D-2097-1, #2097) and the effects of step changes and slide transitions in embedded decks (`folio::live::SlideEffects`, `PresentSession.effects`, `EffectPlayer` in `@folio/viewer`, shared by `folio present` and `<folio-slide>`; #2119; jumps a host marks `forward`, and what `grow` holds shown in every window, `EffectPlayer.hold`; D-2142-1, #2142)
- a press focusing the control it is on, wherever it ends, and a click reaching an element only where its press began on it (`folio_runtime::Session`; D-2120-1, #2120)
- running marks set from layout containers nested at any depth, in table cells and in slide areas, in document order (#1207)
- fills in a shape's palette colour, such as bars by series (`fill: palette`; D-1231-1, #1231)
- data points drawn over every line of a plot, and hollow symbols, a symbol with a `fill` of its own outlined as its line is (D-1223-2, #1223)
- slides split by `slide-overflow` that have steps written part by part in PowerPoint, each part once for every look its steps give it (`pptx::parts`; D-2128-1, #2128)
- pictures sent once to each window of an embedded deck (`PresentSession.picture`, `picturesNamed` and `decode(list, pictures)` in `@folio/viewer`, `SessionController`; D-2121-1, #2121)
- a glossary term kept with its description, in Word too (`TextBlock::is_lone_term`, `styles::loose_term`; D-1219-1, #1219)
- the cells beside a page or column break in a `row-breakable: true` row going on as far as the page has room (D-1206-1, #1206)
- a drawing's legends drawn after everything else in it (PR #2137)
- a double click on the page selecting the word, and a drag on from it whole words (`EditorSession.clickWord`, `CaretMap.word`; D-2118-1, #2118)
- grids that `pptx-grid: shapes` asks for kept whole in easy-to-edit PowerPoint files (D-2126-1, #2126)
- page numberings of their own for front pages (`page-numbering` on page masters, `layout::page::PageNumber`, shown by furniture, references, contents lists and PDF page labels; D-881-1, #881)
- words and components' furniture functions in headers, footers and pieces (`word(listen)`, `WORD_FURNITURE`, `Walker::with_words`; D-2127-1, #2127)
- sliders' tracks in live presentations (`folio_core::runtime::track`, `live_area`, `Placement::track`; D-2027-1) and the pause offered only while something can be paused (`Session::is_pausable`, `PresenterState.pausable`; D-2027-2, #2027)
- what keeps together at a page's end (a template's header with its content, `TextBlock::template_header`, `Builder::keep_lead`; the first lines of a row's cells, `Tear::apart`; header rows counted as written where a rule hides some, `style::shown_headers`; D-2027-3, D-1206-2, D-2049-2, #2027)
- pages numbered apart in Word (sections' own page number formats and starts, `docx::sections`' `numbers`, `folio_ooxml::docx::PageNumbering`; D-881-1, #881)
- the spaces and leading that padding or a border holds kept inside a box at page, column and slide-area breaks, with the spaces after a column set collapsing outside it (`Boundary::walk`, `take_trailing`, `held_spaces`; D-1166-1, #1166, #1167)
- the formula that was double clicked opened, and clicks landing on the pages as drawn, though a layout moves them (`EditorSession.drew`, #2027)
- grids without rows written as a layout, not as a table, in easy-to-edit Office files: side by side as text, boxes and pictures in PowerPoint, a table without lines in Word only where cells stand side by side (D-2201-1, #2201)
- text typed right after an insertion going where the insertion puts the caret (`EditorSession.edit`'s `caret`, #2213)
- the code cleaned up with no change of output but where noted (epic #2174, no benchmark more than 1.5% slower):
  - copies written once: the tables shared across crates (`suggest`, `edit_distance`, `roman`, `Stroke::from_border` in `folio-component`, `is_combining_mark` in `folio-text`), with roman numbers past 3999 in digits in every target (#2163); the tables of package manifests read by one reader (`Table::named`, `Table::section` in `project/de.rs`, #2161); the core's tree helpers (`Value::contents`, `style::holding`, `Node::span`, `db::path_of`, `Build::file_of`, #2162); page requests, flow builders and blank pages (`PageRequest::new`, `Builder::new`, `BuildCx`, #2155); the glyph masks, figures, key names and window connection of the preview, `folio present` and embedded decks (`folio_render::glyph_message`, `figure_svg`, `folio_runtime::key_named`, `viewer/nav.js`, #2165); the tests' helpers (`crates/folio/tests/it/support.rs`, `crates/folio-component/tests/support/`, `packages/test/browser.mjs`, #2148)
  - long files and functions split: the PowerPoint writer into modules, with the PDF-matching deck (`pptx::matched`) and the easy-to-edit deck (`pptx::plain`) over a shared start and end (`pptx::setup`, `pptx::finish`, #2150), its context by what uses it and its functions into named steps (#2151); the Word writer's floats and runs (`docx::floats`, `docx::runs`, #2152) and its tables, backdrops and styles (#2153); the page loop and the deck's step pages (`layout::page::build`, `layout::page::deck`, #2156); the text flow (`layout/flow/`, `layout/flow/builder/`, #2157); `text.rs` and `leaks.rs` (#2159); the slide splitter (`PageMasters`, #2162); Studio's `StudioWindow` (#2170)
  - a presentation's session that records nothing, so that its memory does not grow with its length, and a warning of late updates and stopped cascades in the presenter view of `folio present` (host API 0.2.69 `cut_cascades`; D-2166-1, #2166)
