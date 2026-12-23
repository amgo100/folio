# @folio/graphic-editor

The graphic editor of Folio's editor (SPEC §9.6, §12.4), headless. The
core reads a drawing (`#draw`) as **parts**: each primitive with its
outline and label box on the page, the points its call writes and the rules
of the project's stylesheets that style it. This package selects a part
under the pointer and turns drags into edits of the source:

- a point or an arrow's end dragged writes new coordinates in place of its
  literal, `(2, 3.5)`, snapped to the drawing's grid;
- a primitive dragged whole moves every point of its call;
- a label dragged along its line writes a `label-position` override: on
  the call in local mode, as an id rule of the overrides sheet in strict
  mode (the host must have the sheet open in its `Editor`; the sheet is
  edited first, so a sheet the host cannot edit leaves the drawing's file
  as it was); a free `label`'s point is dragged instead, and a click on a
  label that does not move it only selects its part;
- the drawing's own centre (a cross) and baseline (a line with a grip at its
  left end) dragged, or placed by the tools `center` and `baseline`, write
  `center: (x, y)` and `baseline: y` on the `#draw` call (API 0.2.53). A
  part under the pointer goes before a centre the call does not give;
- arrow keys nudge the selected part by one grid step.

Each drag is one undo step. In strict mode a label drag writes two files;
a core with `change` makes them one linked step (Studio's session undoes
both together), and one without it makes one step in each buffer, with
the same undo group. A build with a `version` (API 0.2.29) reads a drawing
on that version's pages. While a drag lasts, the page coordinates map to
the drawing as they did when it started, since layout moves a drawing on
its page as it grows.

The grid is the snapping grid of the innermost component element around
the drawing that declares one in its editor affordances, else a tenth of
the drawing's unit.

- `GraphicEditor`: `open(at)`, `sourceChanged(event)` (every editing
  event of the buffer, so the drawing's place follows edits made elsewhere;
  `mapOffset` is the mapping), `refresh()`, `select(part)`,
  `pointerDown(page, point)`, `pointerMove(point)`, `pointerUp(point)`,
  `nudge(dx, dy)`, `state` and `subscribe`.
- `toPage`, `fromPage`, `snap`, `partAt`, `pointAt`, `ownAt`, `hitsPart`: the
  geometry as data.
- `addonGraphicCore(project, editor, build)` is the core on `folio-node`
  (API 0.2.18: `Project.graphic`, `Project.graphicLabel`,
  `Editor.graphicEdit`); a host whose core is in another process forwards
  the same four calls of `GraphicCore`.

A point written other than as two numbers (a variable, an expression) is
shown but not dragged, and so is a primitive a loop makes more than once.

`npm run check` type-checks and runs the tests on a scripted core.
`node test/addon.mjs <path to folio.node>` edits the free-body diagram of
SPEC §9.1 by drags on the real addon, in a strict-mode project, and undoes
it.
