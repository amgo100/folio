// The graphic editor on the real addon (folio-node API 0.2.14): the
// free-body diagram of SPEC §9.1 edited by pointer drags alone, in a
// strict-mode project: the reaction's head dragged, the block dragged
// whole, the weight's label dragged to the middle of its arrow (an id rule
// of the overrides sheet). The source stays clean, the build compiles,
// and undo takes each drag back as one step.
//
//     node test/addon.mjs <path to folio.node>

import { createRequire } from "node:module";
import assert from "node:assert/strict";

import { addonGraphicCore, GraphicEditor, toPage } from "../src/index.ts";

const [addonPath] = process.argv.slice(2);
const { Project, Editor } = createRequire(import.meta.url)(addonPath);
const manifest =
  '[project]\nentry = "main.fol"\nedition = "2027"\ncompiler = "0.0.0"\nstyles = ["main.fsty"]\n\n' +
  '[formatting]\nmode = "strict"\noverrides-sheet = "overrides.fsty"\n';
const fbd =
  '#draw(unit: 1cm)[\n' +
  '  #shape(rect((0, 0), (3, 1.5)), class: "block")\n' +
  '  #arrow((1.5, 1.5), (1.5, 3), class: "force", label: $R$)\n' +
  '  #arrow((1.5, 0), (1.5, -1.5), class: "force weight", label: $W$)\n' +
  '] <fig:fbd>\n';
const project = new Project(manifest, null);
project.setSource("main.fsty", "arrow.force { stroke: 1.2pt; label-side: right; }\nshape.block { stroke: 0.6pt; }\n");
project.setSource("overrides.fsty", "");
project.setSource("main.fol", fbd);
const native = new Editor();
native.open(project, "main.fol");
native.open(project, "overrides.fsty");
const editor = new GraphicEditor(addonGraphicCore(project, native, { target: "pdf", variant: null }), "main.fol");

assert.ok(await editor.open(3));
let g = editor.state.graphic;
console.log(`parts: ${g.parts.map((p) => `${p.element} (${p.rules[0]?.selector ?? "no rule"})`).join(", ")}`);

// The reaction's head, dragged up half a unit and right by half.
const head = g.parts[1].points[1].page;
assert.equal(editor.pointerDown(0, head).kind, "point");
await editor.pointerMove({ x: head.x + 7, y: head.y - 7 });
await editor.pointerMove({ x: head.x + 14.2, y: head.y - 14.2 });
await editor.pointerUp();

// The block, dragged right by a unit.
g = editor.state.graphic;
const inside = toPage(g, [1, 0.5]);
assert.equal(editor.pointerDown(0, inside).kind, "move");
await editor.pointerMove(toPage(g, [1.5, 0.5]));
await editor.pointerMove(toPage(g, [2, 0.5]));
await editor.pointerUp();

// The weight's label, to the middle of its arrow.
g = editor.state.graphic;
const box = g.parts[2].labelBox;
assert.equal(editor.pointerDown(0, { x: box.x + 1, y: box.y + 1 }).kind, "label");
await editor.pointerUp(toPage(g, [1.6, -0.75]));

const main = native.text("main.fol");
console.log(main);
assert.equal(
  main,
  '#draw(unit: 1cm)[\n' +
    '  #shape(rect((1, 0), (4, 1.5)), class: "block")\n' +
    '  #arrow((1.5, 1.5), (2, 3.5), class: "force", label: $R$)\n' +
    '  #arrow((1.5, 0), (1.5, -1.5), class: "force weight", label: $W$) <arrow:1>\n' +
    '] <fig:fbd>\n',
);
const sheet = native.text("overrides.fsty");
console.log(sheet);
assert.match(sheet, /label-position: middle;/);
const built = project.compile("pdf", null, null);
assert.ok(!built.hasErrors && built.output, built.diagnostics);

// Undo: the drags come back one step each.
native.undo(project, "main.fol");
native.undo(project, "main.fol");
assert.match(native.text("main.fol"), /#arrow\(\(1\.5, 1\.5\), \(2, 3\.5\)/);
native.undo(project, "main.fol");
assert.equal(native.text("main.fol"), fbd);
console.log("graphic editor on the addon: ok");
